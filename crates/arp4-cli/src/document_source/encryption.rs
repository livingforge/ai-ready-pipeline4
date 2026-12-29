//! Office's encryption of Open XML packages ([MS-OFFCRYPTO]).
//!
//! An encrypted package is stored in the `EncryptedPackage` stream of an OLE
//! compound file. With a password, `EncryptionInfo` describes how the key
//! follows from it: Agile encryption (Office 2010 and later) or Standard
//! encryption (Office 2007). Rights management (IRM and sensitivity labels)
//! uses the same container without `EncryptionInfo`; its key is issued by the
//! rights management service to a signed-in user, so only Office removes it.

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use roxmltree::{Document, Node};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};
use std::io::{Cursor, Read};

const OLE: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const PASSWORD_ENCRYPTOR: &str = "http://schemas.microsoft.com/office/2006/keyEncryptor/password";
/// Agile encryption encrypts the package in segments of this size.
const SEGMENT: usize = 4096;
/// The largest package decrypted, as for unencrypted originals.
const MAX_PACKAGE: u64 = 512 * 1024 * 1024;

/// How an Office file is encrypted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    /// Encrypted with a password ("Encrypt with Password").
    Password,
    /// Encrypted by rights management: IRM or a sensitivity label.
    RightsManagement,
}

impl Protection {
    pub fn name(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::RightsManagement => "rights_management",
        }
    }
}

/// An original that opens only with its protection removed. Import leaves it
/// alone unless the project lets it remove the protection.
#[derive(Debug)]
pub struct Protected {
    pub protection: Protection,
    /// Whether `documents unprotect` removes the protection; a PDF's is
    /// removed outside ARP.
    pub removable: bool,
    message: String,
}

impl Protected {
    /// An encrypted Office package.
    pub fn office(protection: Protection) -> Self {
        let message = match protection {
            Protection::Password => {
                "the file is encrypted with a password and is not imported; with the user's approval, remove the encryption from the original with documents unprotect <original> --approved-by <user> --password-stdin"
            }
            Protection::RightsManagement => {
                "the file is encrypted by IRM or a sensitivity label and is not imported; with the user's approval, remove the protection from the original with documents unprotect <original> --approved-by <user>"
            }
        };
        Self {
            protection,
            removable: true,
            message: message.to_owned(),
        }
    }

    /// A PDF that opens with a password only.
    pub fn pdf_password() -> Self {
        Self {
            protection: Protection::Password,
            removable: false,
            message: "the PDF needs a password to open and is not imported; ARP does not remove the encryption of a PDF, so replace it with a copy saved without the password".to_owned(),
        }
    }

    /// A cover page wrapping a document encrypted with the filter `payload`.
    pub fn pdf_payload(payload: &str) -> Self {
        Self {
            protection: Protection::RightsManagement,
            removable: false,
            message: format!(
                "the PDF wraps an encrypted document ({payload}) in a cover page whose text is only a notice that it is protected, and is not imported; \
                 replace it with a copy whose protection was removed by an account allowed to remove it"
            ),
        }
    }
}

impl std::fmt::Display for Protected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Protected {}

/// Whether a file starting with `start` is an OLE compound file, as an
/// encrypted Office package is.
pub fn compound_file(start: &[u8]) -> bool {
    start.starts_with(&OLE)
}

/// How `raw` is encrypted, or `None` when it is not an encrypted Office package.
pub fn protection(raw: &[u8]) -> Option<Protection> {
    if !compound_file(raw) {
        return None;
    }
    let file = cfb::CompoundFile::open(Cursor::new(raw)).ok()?;
    if !file.is_stream("/EncryptedPackage") {
        return None;
    }
    Some(if file.is_stream("/EncryptionInfo") {
        Protection::Password
    } else {
        Protection::RightsManagement
    })
}

/// The package of a password-encrypted file, decrypted with the first of
/// `passwords` that opens it.
pub fn decrypt(raw: &[u8], passwords: &[String]) -> Result<Vec<u8>> {
    let mut file = cfb::CompoundFile::open(Cursor::new(raw)).context("not an OLE compound file")?;
    let info = stream(&mut file, "/EncryptionInfo")?;
    let package = stream(&mut file, "/EncryptedPackage")?;
    ensure!(
        package.len() >= 8,
        "the encrypted package is shorter than its size field"
    );
    let size = u64::from_le_bytes(package[..8].try_into()?);
    ensure!(
        size <= MAX_PACKAGE && size <= (package.len() - 8) as u64,
        "the encrypted package declares {size} bytes, more than it holds or the size budget allows"
    );
    let scheme = Scheme::parse(&info)?;
    ensure!(
        !passwords.is_empty(),
        "the file is encrypted with a password; pass it on standard input with --password-stdin"
    );
    for password in passwords {
        if let Some(key) = scheme.key(password)? {
            let mut plain = scheme.decrypt_package(&key, &package)?;
            ensure!(
                plain.len() as u64 >= size,
                "the encrypted package is shorter than its declared size"
            );
            plain.truncate(size as usize);
            return Ok(plain);
        }
    }
    bail!(
        "none of the {} password(s) given opens the file",
        passwords.len()
    )
}

fn stream(file: &mut cfb::CompoundFile<Cursor<&[u8]>>, path: &str) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    file.open_stream(path)
        .with_context(|| format!("the encrypted file has no {path} stream"))?
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[derive(Clone, Copy)]
enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    fn named(name: &str) -> Result<Self> {
        Ok(match name {
            "SHA1" | "SHA-1" => Self::Sha1,
            "SHA256" => Self::Sha256,
            "SHA384" => Self::Sha384,
            "SHA512" => Self::Sha512,
            _ => bail!("unsupported encryption hash algorithm {name}"),
        })
    }

    fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        fn run<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut hasher = D::new();
            for part in parts {
                hasher.update(part);
            }
            hasher.finalize().to_vec()
        }
        match self {
            Self::Sha1 => run::<Sha1>(parts),
            Self::Sha256 => run::<Sha256>(parts),
            Self::Sha384 => run::<Sha384>(parts),
            Self::Sha512 => run::<Sha512>(parts),
        }
    }

    fn block_size(self) -> usize {
        match self {
            Self::Sha1 | Self::Sha256 => 64,
            Self::Sha384 | Self::Sha512 => 128,
        }
    }

    /// HMAC (RFC 2104) of `message` under `key`.
    fn hmac(self, key: &[u8], message: &[u8]) -> Vec<u8> {
        let mut block = if key.len() > self.block_size() {
            self.digest(&[key])
        } else {
            key.to_vec()
        };
        block.resize(self.block_size(), 0);
        let inner: Vec<u8> = block.iter().map(|b| b ^ 0x36).collect();
        let outer: Vec<u8> = block.iter().map(|b| b ^ 0x5C).collect();
        let inner = self.digest(&[&inner, message]);
        self.digest(&[&outer, &inner])
    }

    /// The password hash both schemes start from: the salted hash of the
    /// UTF-16LE password, hashed again `spins` times with the iteration number.
    fn spun(self, salt: &[u8], password: &str, spins: u32) -> Vec<u8> {
        let password: Vec<u8> = password.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut hash = self.digest(&[salt, &password]);
        for i in 0..spins {
            hash = self.digest(&[&i.to_le_bytes(), &hash]);
        }
        hash
    }
}

/// `bytes` cut or padded with 0x36 to `length`, as keys and IVs are sized.
fn sized(mut bytes: Vec<u8>, length: usize) -> Vec<u8> {
    bytes.resize(length, 0x36);
    bytes
}

enum Aes {
    Aes128(aes::Aes128),
    Aes192(aes::Aes192),
    Aes256(aes::Aes256),
}

impl Aes {
    fn new(key: &[u8]) -> Result<Self> {
        use aes::cipher::KeyInit;
        Ok(match key.len() {
            16 => Self::Aes128(aes::Aes128::new_from_slice(key)?),
            24 => Self::Aes192(aes::Aes192::new_from_slice(key)?),
            32 => Self::Aes256(aes::Aes256::new_from_slice(key)?),
            n => bail!("unsupported AES key length of {} bits", n * 8),
        })
    }

    fn decrypt_block(&self, block: &mut [u8]) {
        use aes::cipher::{Array, BlockCipherDecrypt};
        let block = <&mut Array<u8, _>>::try_from(block).expect("AES block");
        match self {
            Self::Aes128(cipher) => cipher.decrypt_block(block),
            Self::Aes192(cipher) => cipher.decrypt_block(block),
            Self::Aes256(cipher) => cipher.decrypt_block(block),
        }
    }

    fn ecb(&self, data: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            data.len().is_multiple_of(16),
            "encrypted data is not a whole number of AES blocks"
        );
        let mut plain = data.to_vec();
        for block in plain.as_chunks_mut::<16>().0 {
            self.decrypt_block(block);
        }
        Ok(plain)
    }

    fn cbc(&self, iv: &[u8], data: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            data.len().is_multiple_of(16),
            "encrypted data is not a whole number of AES blocks"
        );
        let mut plain = data.to_vec();
        let mut previous = iv;
        let blocks = data.as_chunks::<16>().0;
        for (block, cipher) in plain.as_chunks_mut::<16>().0.iter_mut().zip(blocks) {
            self.decrypt_block(block);
            for (byte, chained) in block.iter_mut().zip(previous) {
                *byte ^= chained;
            }
            previous = cipher;
        }
        Ok(plain)
    }
}

/// The parameters of one AES key in Agile encryption: `keyData` for the
/// package and `encryptedKey` for the password.
struct KeyParameters {
    salt: Vec<u8>,
    block_size: usize,
    key_bytes: usize,
    hash: Hash,
}

impl KeyParameters {
    fn parse(node: Node<'_, '_>) -> Result<Self> {
        let attribute = |name: &str| {
            node.attribute(name)
                .with_context(|| format!("{} has no {name}", node.tag_name().name()))
        };
        let cipher = attribute("cipherAlgorithm")?;
        ensure!(
            cipher == "AES",
            "unsupported encryption cipher {cipher}; only AES is supported"
        );
        let chaining = attribute("cipherChaining")?;
        ensure!(
            chaining == "ChainingModeCBC",
            "unsupported cipher chaining {chaining}"
        );
        let block_size: usize = attribute("blockSize")?.parse()?;
        ensure!(
            block_size == 16,
            "AES uses 16-byte blocks, not {block_size}"
        );
        let bits: usize = attribute("keyBits")?.parse()?;
        Ok(Self {
            salt: base64(attribute("saltValue")?)?,
            block_size,
            key_bytes: bits / 8,
            hash: Hash::named(attribute("hashAlgorithm")?)?,
        })
    }

    fn iv(&self, block_key: &[u8]) -> Vec<u8> {
        sized(self.hash.digest(&[&self.salt, block_key]), self.block_size)
    }
}

fn base64(value: &str) -> Result<Vec<u8>> {
    Ok(STANDARD.decode(value.trim())?)
}

enum Scheme {
    Agile {
        data: KeyParameters,
        password: KeyParameters,
        spins: u32,
        verifier_input: Vec<u8>,
        verifier_hash: Vec<u8>,
        key: Vec<u8>,
        integrity: Option<(Vec<u8>, Vec<u8>)>,
    },
    Standard {
        salt: Vec<u8>,
        key_bytes: usize,
        verifier: Vec<u8>,
        verifier_hash: Vec<u8>,
    },
}

impl Scheme {
    fn parse(info: &[u8]) -> Result<Self> {
        ensure!(info.len() >= 8, "EncryptionInfo is truncated");
        let major = u16::from_le_bytes([info[0], info[1]]);
        let minor = u16::from_le_bytes([info[2], info[3]]);
        match (major, minor) {
            (4, 4) => Self::agile(&info[8..]),
            (2..=4, 2) => Self::standard(info),
            (3 | 4, 3) => bail!("extensible encryption is not supported"),
            _ => bail!("unsupported encryption version {major}.{minor}"),
        }
    }

    fn agile(xml: &[u8]) -> Result<Self> {
        let text = std::str::from_utf8(xml).context("EncryptionInfo is not UTF-8")?;
        let doc = Document::parse(text.trim_start_matches('\u{feff}'))?;
        let element = |name: &str| {
            doc.descendants()
                .find(|node| node.is_element() && node.tag_name().name() == name)
        };
        let data = element("keyData").context("EncryptionInfo has no keyData")?;
        let encryptor = doc
            .descendants()
            .find(|node| {
                node.tag_name().name() == "keyEncryptor"
                    && node.attribute("uri") == Some(PASSWORD_ENCRYPTOR)
            })
            .and_then(|node| {
                node.children()
                    .find(|child| child.tag_name().name() == "encryptedKey")
            })
            .context("the file is not encrypted with a password")?;
        let value = |name: &str| {
            base64(
                encryptor
                    .attribute(name)
                    .with_context(|| format!("encryptedKey has no {name}"))?,
            )
        };
        let integrity = match element("dataIntegrity") {
            Some(node) => {
                let value = |name: &str| {
                    base64(
                        node.attribute(name)
                            .with_context(|| format!("dataIntegrity has no {name}"))?,
                    )
                };
                Some((value("encryptedHmacKey")?, value("encryptedHmacValue")?))
            }
            None => None,
        };
        Ok(Self::Agile {
            data: KeyParameters::parse(data)?,
            password: KeyParameters::parse(encryptor)?,
            spins: {
                let spins = encryptor
                    .attribute("spinCount")
                    .context("encryptedKey has no spinCount")?
                    .parse()?;
                // Office takes ten million at most; each costs a hash for
                // every password tried.
                ensure!(spins <= 10_000_000, "spinCount exceeds what Office accepts");
                spins
            },
            verifier_input: value("encryptedVerifierHashInput")?,
            verifier_hash: value("encryptedVerifierHashValue")?,
            key: value("encryptedKeyValue")?,
            integrity,
        })
    }

    fn standard(info: &[u8]) -> Result<Self> {
        let u32_at = |at: usize| -> Result<u32> {
            Ok(u32::from_le_bytes(
                info.get(at..at + 4)
                    .context("EncryptionInfo is truncated")?
                    .try_into()?,
            ))
        };
        let flags = u32_at(4)?;
        ensure!(
            flags & 0x24 == 0x24 && flags & 0x10 == 0,
            "unsupported Standard encryption: only AES is supported"
        );
        let header_size = u32_at(8)? as usize;
        let header = 12;
        let algorithm = u32_at(header + 8)?;
        ensure!(
            matches!(algorithm, 0x660E..=0x6610),
            "unsupported Standard encryption algorithm {algorithm:#x}"
        );
        let hash = u32_at(header + 12)?;
        ensure!(
            hash == 0 || hash == 0x8004,
            "unsupported Standard encryption hash {hash:#x}"
        );
        let key_bits = u32_at(header + 16)? as usize;
        let verifier = header + header_size;
        let salt_size = u32_at(verifier)? as usize;
        ensure!(salt_size == 16, "unsupported salt size {salt_size}");
        let bytes = |from: usize, length: usize| -> Result<Vec<u8>> {
            Ok(info
                .get(from..from + length)
                .context("EncryptionInfo is truncated")?
                .to_vec())
        };
        Ok(Self::Standard {
            salt: bytes(verifier + 4, 16)?,
            key_bytes: key_bits / 8,
            verifier: bytes(verifier + 20, 16)?,
            verifier_hash: bytes(verifier + 40, 32)?,
        })
    }

    /// The key that decrypts the package, or `None` when `password` is wrong.
    fn key(&self, password: &str) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Agile {
                password: parameters,
                spins,
                verifier_input,
                verifier_hash,
                key,
                data,
                ..
            } => {
                let hash = parameters.hash;
                let spun = hash.spun(&parameters.salt, password, *spins);
                let decrypt = |block_key: &[u8], encrypted: &[u8]| {
                    let key = sized(hash.digest(&[&spun, block_key]), parameters.key_bytes);
                    Aes::new(&key)?.cbc(&parameters.salt, encrypted)
                };
                let input = decrypt(
                    &[0xFE, 0xA7, 0xD2, 0x76, 0x3B, 0x4B, 0x9E, 0x79],
                    verifier_input,
                )?;
                let expected = decrypt(
                    &[0xD7, 0xAA, 0x0F, 0x6D, 0x30, 0x61, 0x34, 0x4E],
                    verifier_hash,
                )?;
                let input = input
                    .get(..parameters.salt.len())
                    .context("verifier is truncated")?;
                let actual = hash.digest(&[input]);
                if expected.get(..actual.len()) != Some(actual.as_slice()) {
                    return Ok(None);
                }
                let mut secret = decrypt(&[0x14, 0x6E, 0x0B, 0xE7, 0xAB, 0xAC, 0xD0, 0xD6], key)?;
                ensure!(
                    secret.len() >= data.key_bytes,
                    "the encrypted key is truncated"
                );
                secret.truncate(data.key_bytes);
                Ok(Some(secret))
            }
            Self::Standard {
                salt,
                key_bytes,
                verifier,
                verifier_hash,
            } => {
                let hash = Hash::Sha1;
                let spun = hash.spun(salt, password, 50_000);
                let last = hash.digest(&[&spun, &0u32.to_le_bytes()]);
                let derived = |fill: u8| {
                    let mut buffer = [fill; 64];
                    for (byte, h) in buffer.iter_mut().zip(&last) {
                        *byte ^= h;
                    }
                    hash.digest(&[&buffer])
                };
                let mut key = derived(0x36);
                key.extend(derived(0x5C));
                key.truncate(*key_bytes);
                let cipher = Aes::new(&key)?;
                let verifier = cipher.ecb(verifier)?;
                let expected = cipher.ecb(verifier_hash)?;
                Ok((expected[..20] == hash.digest(&[&verifier])[..]).then_some(key))
            }
        }
    }

    /// The decrypted package, with the size field removed and the padding of
    /// the last block left on.
    fn decrypt_package(&self, key: &[u8], package: &[u8]) -> Result<Vec<u8>> {
        let cipher = Aes::new(key)?;
        let encrypted = &package[8..];
        match self {
            Self::Agile {
                data, integrity, ..
            } => {
                if let Some((hmac_key, hmac_value)) = integrity {
                    let decrypt = |block_key: &[u8], value: &[u8]| -> Result<Vec<u8>> {
                        let mut plain = cipher.cbc(&data.iv(block_key), value)?;
                        plain.truncate(data.hash.digest(&[]).len());
                        Ok(plain)
                    };
                    let hmac_key =
                        decrypt(&[0x5F, 0xB2, 0xAD, 0x01, 0x0C, 0xB9, 0xE1, 0xF6], hmac_key)?;
                    let expected = decrypt(
                        &[0xA0, 0x67, 0x7F, 0x02, 0xB2, 0x2C, 0x84, 0x33],
                        hmac_value,
                    )?;
                    ensure!(
                        data.hash.hmac(&hmac_key, package) == expected,
                        "the encrypted package fails its integrity check; the file is damaged"
                    );
                }
                let mut plain = Vec::with_capacity(encrypted.len());
                for (index, segment) in encrypted.chunks(SEGMENT).enumerate() {
                    let iv = data.iv(&(index as u32).to_le_bytes());
                    plain.extend(cipher.cbc(&iv, segment)?);
                }
                Ok(plain)
            }
            Self::Standard { .. } => {
                let whole = encrypted.len() - encrypted.len() % 16;
                cipher.ecb(&encrypted[..whole])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::{Array, BlockCipherEncrypt, KeyInit};
    use std::io::Write;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    }

    /// AES-128 encryption of `data` padded with zeros to whole blocks,
    /// chained from `iv` (CBC) or not (ECB).
    fn encrypt(key: &[u8], data: &[u8], iv: Option<&[u8]>) -> Vec<u8> {
        let cipher = aes::Aes128::new_from_slice(key).unwrap();
        let mut out = data.to_vec();
        out.resize(data.len().div_ceil(16) * 16, 0);
        let mut previous = iv.map(<[u8]>::to_vec);
        for block in out.as_chunks_mut::<16>().0 {
            if let Some(previous) = &previous {
                for (byte, chained) in block.iter_mut().zip(previous) {
                    *byte ^= chained;
                }
            }
            cipher.encrypt_block(<&mut Array<u8, _>>::try_from(block.as_mut_slice()).unwrap());
            if previous.is_some() {
                previous = Some(block.to_vec());
            }
        }
        out
    }

    fn compound_file(streams: &[(&str, &[u8])]) -> Vec<u8> {
        let mut file = cfb::CompoundFile::create(Cursor::new(vec![])).unwrap();
        for (name, bytes) in streams {
            file.create_stream(name).unwrap().write_all(bytes).unwrap();
        }
        file.flush().unwrap();
        file.into_inner().into_inner()
    }

    fn refusal(info: &[u8]) -> String {
        match Scheme::parse(info) {
            Ok(_) => panic!("the encryption info was accepted"),
            Err(error) => format!("{error:#}"),
        }
    }

    const PARAMETERS: &str = r#"saltSize="16" blockSize="16" keyBits="128" hashSize="64" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="SHA512""#;

    /// Agile `EncryptionInfo` with the attributes `data` of `keyData`,
    /// `encryptor` of the password's `encryptedKey` and the element
    /// `integrity`.
    fn agile_info(data: &str, encryptor: &str, integrity: &str) -> Vec<u8> {
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><encryption xmlns="http://schemas.microsoft.com/office/2006/encryption" xmlns:p="{PASSWORD_ENCRYPTOR}"><keyData {data}/>{integrity}<keyEncryptors><keyEncryptor uri="{PASSWORD_ENCRYPTOR}"><p:encryptedKey {encryptor}/></keyEncryptor></keyEncryptors></encryption>"#
        );
        let mut info = vec![4, 0, 4, 0, 0x40, 0, 0, 0];
        info.extend(xml.as_bytes());
        info
    }

    /// Valid encryptor attributes, which decrypt to nothing in particular.
    fn encryptor() -> String {
        let value = STANDARD.encode([0u8; 64]);
        format!(
            r#"spinCount="10" {PARAMETERS} saltValue="{}" encryptedVerifierHashInput="{value}" encryptedVerifierHashValue="{value}" encryptedKeyValue="{value}""#,
            STANDARD.encode([0u8; 16])
        )
    }

    const DATA_SALT: [u8; 16] = [0x11; 16];
    const PASSWORD_SALT: [u8; 16] = [0x22; 16];
    const SECRET: [u8; 16] = [0x33; 16];

    /// `package` encrypted with Agile encryption (AES-128, SHA-512) under
    /// `password`, with its integrity check.
    fn agile_file(package: &[u8], password: &str) -> Vec<u8> {
        let hash = Hash::Sha512;
        let spins = 10;
        let spun = hash.spun(&PASSWORD_SALT, password, spins);
        let with_password = |block_key: &[u8], data: &[u8]| {
            let key = sized(hash.digest(&[&spun, block_key]), 16);
            STANDARD.encode(encrypt(&key, data, Some(&PASSWORD_SALT)))
        };
        let verifier = [0x44u8; 16];
        let verifier_input =
            with_password(&[0xFE, 0xA7, 0xD2, 0x76, 0x3B, 0x4B, 0x9E, 0x79], &verifier);
        let verifier_hash = with_password(
            &[0xD7, 0xAA, 0x0F, 0x6D, 0x30, 0x61, 0x34, 0x4E],
            &hash.digest(&[&verifier]),
        );
        let key_value = with_password(&[0x14, 0x6E, 0x0B, 0xE7, 0xAB, 0xAC, 0xD0, 0xD6], &SECRET);

        let mut stream = (package.len() as u64).to_le_bytes().to_vec();
        for (index, segment) in package.chunks(SEGMENT).enumerate() {
            let iv = sized(
                hash.digest(&[&DATA_SALT, &(index as u32).to_le_bytes()]),
                16,
            );
            stream.extend(encrypt(&SECRET, segment, Some(&iv)));
        }
        let hmac_key = [0x55u8; 64];
        let hmac_value = hash.hmac(&hmac_key, &stream);
        let with_secret = |block_key: &[u8], data: &[u8]| {
            let iv = sized(hash.digest(&[&DATA_SALT, block_key]), 16);
            STANDARD.encode(encrypt(&SECRET, data, Some(&iv)))
        };
        let integrity = format!(
            r#"<dataIntegrity encryptedHmacKey="{}" encryptedHmacValue="{}"/>"#,
            with_secret(&[0x5F, 0xB2, 0xAD, 0x01, 0x0C, 0xB9, 0xE1, 0xF6], &hmac_key),
            with_secret(
                &[0xA0, 0x67, 0x7F, 0x02, 0xB2, 0x2C, 0x84, 0x33],
                &hmac_value
            ),
        );
        let info = agile_info(
            &format!(r#"{PARAMETERS} saltValue="{}""#, STANDARD.encode(DATA_SALT)),
            &format!(
                r#"spinCount="{spins}" {PARAMETERS} saltValue="{}" encryptedVerifierHashInput="{verifier_input}" encryptedVerifierHashValue="{verifier_hash}" encryptedKeyValue="{key_value}""#,
                STANDARD.encode(PASSWORD_SALT)
            ),
            &integrity,
        );
        compound_file(&[("/EncryptionInfo", &info), ("/EncryptedPackage", &stream)])
    }

    #[test]
    fn hmac_matches_the_rfc_2202_and_rfc_4231_vectors() {
        let message = b"what do ya want for nothing?";
        assert_eq!(
            Hash::Sha1.hmac(b"Jefe", message),
            hex("effcdf6ae5eb2fa2d27416d5f184df9c259a7c79")
        );
        assert_eq!(
            Hash::Sha256.hmac(b"Jefe", message),
            hex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843")
        );
        assert_eq!(
            Hash::Sha384.hmac(b"Jefe", message),
            hex(
                "af45d2e376484031617f78d2b58a6b1b9c7ef464f5a01b47e42ec3736322445e8e2240ca5e69e2c78b3239ecfab21649"
            )
        );
        // A key longer than the hash's block is hashed first.
        let long_key = [0xAAu8; 131];
        let message = b"Test Using Larger Than Block-Size Key - Hash Key First";
        assert_eq!(
            Hash::Sha256.hmac(&long_key, message),
            hex("60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54")
        );
        assert_eq!(
            Hash::Sha512.hmac(&long_key, message),
            hex(
                "80b24263c7c1a3ebb71493c1dd7be8b49b46d1f41b4aeec1121b013783f8f3526b56d037e05f2598bd0fd2215d6a1e5295e64f73f63f0aec8b915a985d786598"
            )
        );
    }

    /// Expected values computed independently with Python's hashlib.
    #[test]
    fn the_password_hash_is_the_salted_utf16_hash_spun_with_the_iteration_number() {
        let salt: Vec<u8> = (0..16).collect();
        assert_eq!(
            Hash::Sha1.spun(&salt, "pw", 0),
            hex("d99590d2f869b29fd0481d293b1278086520e554")
        );
        assert_eq!(
            Hash::Sha512.spun(&salt, "パスワード", 3),
            hex(
                "4a6e7e084156ee541eaddd643e49cda18d33e4a2aff2df12582fbe854d46d05c4dae9176c89c598b6e1ac5470159d8cbe98eb22843ed9899706c1e7fb9b8b744"
            )
        );
    }

    #[test]
    fn hash_names_follow_the_encryption_info_spelling() {
        assert_eq!(Hash::named("SHA-1").unwrap().digest(&[]).len(), 20);
        assert_eq!(Hash::named("SHA1").unwrap().digest(&[]).len(), 20);
        assert_eq!(Hash::named("SHA384").unwrap().block_size(), 128);
        assert!(Hash::named("MD5").is_err());
        assert!(Hash::named("sha256").is_err());
    }

    #[test]
    fn keys_and_ivs_are_cut_or_padded_with_0x36() {
        assert_eq!(sized(vec![1, 2, 3], 5), vec![1, 2, 3, 0x36, 0x36]);
        assert_eq!(sized(vec![1, 2, 3], 2), vec![1, 2]);
    }

    #[test]
    fn aes_decrypts_the_fips_197_and_sp_800_38a_vectors() {
        let plain = hex("00112233445566778899aabbccddeeff");
        let aes128 = Aes::new(&hex("000102030405060708090a0b0c0d0e0f")).unwrap();
        assert_eq!(
            aes128
                .ecb(&hex("69c4e0d86a7b0430d8cdb78070b4c55a"))
                .unwrap(),
            plain
        );
        let aes256 = Aes::new(&(0..32).collect::<Vec<u8>>()).unwrap();
        assert_eq!(
            aes256
                .ecb(&hex("8ea2b7ca516745bfeafc49904b496089"))
                .unwrap(),
            plain
        );
        // CBC chains each block from the cipher text before it.
        let cbc = Aes::new(&hex("2b7e151628aed2a6abf7158809cf4f3c")).unwrap();
        assert_eq!(
            cbc.cbc(
                &hex("000102030405060708090a0b0c0d0e0f"),
                &hex("7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2"),
            )
            .unwrap(),
            hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51")
        );
    }

    #[test]
    fn aes_refuses_partial_blocks_and_unsupported_key_lengths() {
        let cipher = Aes::new(&[0; 16]).unwrap();
        assert!(cipher.ecb(&[0; 15]).is_err());
        assert!(cipher.cbc(&[0; 16], &[0; 17]).is_err());
        assert!(Aes::new(&[0; 24]).is_ok());
        let error = Aes::new(&[0; 20]).err().unwrap();
        assert!(error.to_string().contains("160 bits"), "{error}");
    }

    #[test]
    fn encryption_info_of_other_versions_or_cut_short_is_refused() {
        assert!(refusal(&[4, 0, 4, 0]).contains("truncated"));
        assert!(refusal(&[3, 0, 3, 0, 0, 0, 0, 0]).contains("extensible"));
        assert!(refusal(&[1, 0, 1, 0, 0, 0, 0, 0]).contains("version 1.1"));
        // Standard encryption with AES flags but no header after them.
        assert!(refusal(&[3, 0, 2, 0, 0x24, 0, 0, 0, 0x20, 0, 0, 0]).contains("truncated"));
        // Standard encryption without the AES flag (RC4).
        assert!(refusal(&[3, 0, 2, 0, 0x04, 0, 0, 0, 0x20, 0, 0, 0]).contains("only AES"));
    }

    #[test]
    fn agile_encryption_other_than_aes_cbc_with_a_bounded_spin_count_is_refused() {
        let data = format!(r#"{PARAMETERS} saltValue="{}""#, STANDARD.encode([0u8; 16]));
        assert!(Scheme::parse(&agile_info(&data, &encryptor(), "")).is_ok());
        for (from, to, message) in [
            (r#""AES""#, r#""3DES""#, "only AES"),
            ("ChainingModeCBC", "ChainingModeCFB", "chaining"),
            (r#"blockSize="16""#, r#"blockSize="8""#, "16-byte blocks"),
            ("SHA512", "MD5", "hash algorithm"),
        ] {
            let error = refusal(&agile_info(&data.replace(from, to), &encryptor(), ""));
            assert!(error.contains(message), "{error}");
        }
        let error = refusal(&agile_info(
            &data,
            &encryptor().replace(r#"spinCount="10""#, r#"spinCount="10000001""#),
            "",
        ));
        assert!(error.contains("spinCount"), "{error}");
        let error = refusal(&agile_info(
            &data,
            &encryptor().replace("encryptedKeyValue", "otherValue"),
            "",
        ));
        assert!(error.contains("encryptedKeyValue"), "{error}");
        // A file whose keys are only for certificates has no password.
        let mut certificate = agile_info(&data, &encryptor(), "");
        let xml = String::from_utf8(certificate.split_off(8))
            .unwrap()
            .replace(
                PASSWORD_ENCRYPTOR,
                "http://schemas.microsoft.com/office/2006/keyEncryptor/certificate",
            );
        certificate.extend(xml.as_bytes());
        assert!(refusal(&certificate).contains("not encrypted with a password"));
    }

    /// The key follows from the password as [MS-OFFCRYPTO] 2.3.4.7 says; the
    /// expected key was computed independently with Python's hashlib.
    #[test]
    fn standard_encryption_derives_the_known_key_and_a_wrong_password_opens_nothing() {
        let key = hex("b12ce65640930d35c329652c86686fd9");
        let salt = [0x66u8; 16];
        let verifier = [0x77u8; 16];
        let mut header = vec![];
        for value in [0x24u32, 0, 0x660E, 0x8004, 128, 0x18, 0, 0] {
            header.extend(value.to_le_bytes());
        }
        header.extend(b"P\0\0\0");
        let mut info = vec![3, 0, 2, 0];
        info.extend(0x24u32.to_le_bytes());
        info.extend((header.len() as u32).to_le_bytes());
        info.extend(&header);
        info.extend(16u32.to_le_bytes());
        info.extend(salt);
        info.extend(encrypt(&key, &verifier, None));
        info.extend(20u32.to_le_bytes());
        info.extend(encrypt(&key, &Hash::Sha1.digest(&[&verifier]), None));

        let scheme = Scheme::parse(&info).unwrap();
        assert_eq!(scheme.key("Password1234_").unwrap(), Some(key.clone()));
        assert_eq!(scheme.key("password1234_").unwrap(), None);

        let package = b"PK\x03\x04 a package of twenty-nine";
        let mut stream = (package.len() as u64).to_le_bytes().to_vec();
        stream.extend(encrypt(&key, package, None));
        let mut plain = scheme.decrypt_package(&key, &stream).unwrap();
        plain.truncate(package.len());
        assert_eq!(plain, package);

        let mut odd = info.clone();
        odd[12 + header.len()] = 8;
        assert!(refusal(&odd).contains("salt size 8"));
    }

    #[test]
    fn an_agile_package_of_several_segments_decrypts_with_the_right_password_only() {
        let package: Vec<u8> = (0..SEGMENT + 904).map(|i| (i % 251) as u8).collect();
        let file = agile_file(&package, "secret");
        let passwords = |list: &[&str]| list.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();

        assert_eq!(
            decrypt(&file, &passwords(&["wrong", "secret"])).unwrap(),
            package
        );
        let error = decrypt(&file, &passwords(&["wrong", "Secret"])).unwrap_err();
        assert!(error.to_string().contains("none of the 2"), "{error}");
        let error = decrypt(&file, &[]).unwrap_err();
        assert!(error.to_string().contains("--password-stdin"), "{error}");
    }

    #[test]
    fn an_agile_package_altered_after_encryption_fails_its_integrity_check() {
        let package = vec![0x5Au8; 100];
        let file = agile_file(&package, "secret");
        let mut compound = cfb::CompoundFile::open(Cursor::new(file.as_slice())).unwrap();
        let info = stream(&mut compound, "/EncryptionInfo").unwrap();
        let mut encrypted = stream(&mut compound, "/EncryptedPackage").unwrap();
        *encrypted.last_mut().unwrap() ^= 1;
        let altered = compound_file(&[
            ("/EncryptionInfo", &info),
            ("/EncryptedPackage", &encrypted),
        ]);
        let error = decrypt(&altered, &["secret".to_owned()]).unwrap_err();
        assert!(error.to_string().contains("integrity"), "{error}");
    }

    #[test]
    fn an_encrypted_package_declaring_more_than_it_holds_is_refused() {
        let info = agile_info(
            &format!(r#"{PARAMETERS} saltValue="{}""#, STANDARD.encode([0u8; 16])),
            &encryptor(),
            "",
        );
        let mut package = 33u64.to_le_bytes().to_vec();
        package.extend([0u8; 32]);
        let file = compound_file(&[("/EncryptionInfo", &info), ("/EncryptedPackage", &package)]);
        let error = decrypt(&file, &["x".to_owned()]).unwrap_err();
        assert!(error.to_string().contains("declares 33 bytes"), "{error}");

        let short = compound_file(&[("/EncryptionInfo", &info), ("/EncryptedPackage", b"1234")]);
        let error = decrypt(&short, &["x".to_owned()]).unwrap_err();
        assert!(error.to_string().contains("size field"), "{error}");
    }

    #[test]
    fn protection_tells_a_password_from_rights_management_and_ignores_other_files() {
        assert_eq!(
            protection(&compound_file(&[
                ("/EncryptionInfo", b"info"),
                ("/EncryptedPackage", b"package"),
            ])),
            Some(Protection::Password)
        );
        assert_eq!(
            protection(&compound_file(&[("/EncryptedPackage", b"package")])),
            Some(Protection::RightsManagement)
        );
        // A binary Office file (.doc) is a compound file without a package.
        assert_eq!(
            protection(&compound_file(&[("/WordDocument", b"text")])),
            None
        );
        assert_eq!(protection(b"PK\x03\x04"), None);
        // A file that only starts like a compound file.
        assert_eq!(protection(&OLE), None);
    }
}
