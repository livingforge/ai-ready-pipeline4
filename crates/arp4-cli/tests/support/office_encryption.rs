//! Office encryption ([MS-OFFCRYPTO]) of an Open XML package for tests, with
//! fixed salts and keys. The Excel-encrypted fixture checks decryption against
//! Office itself; these cover the other applications and parameters.
use aes::cipher::{Array, BlockCipherEncrypt, KeyInit};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha1::Sha1;
use sha2::{Digest, Sha512};
use std::io::{Cursor, Write};

#[derive(Clone, Copy)]
pub enum Hash {
    Sha1,
    Sha512,
}

impl Hash {
    fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "SHA1",
            Self::Sha512 => "SHA512",
        }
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
            Self::Sha512 => run::<Sha512>(parts),
        }
    }

    fn hmac(self, key: &[u8], message: &[u8]) -> Vec<u8> {
        let size = match self {
            Self::Sha1 => 64,
            Self::Sha512 => 128,
        };
        let mut block = key.to_vec();
        block.resize(size, 0);
        let inner: Vec<u8> = block.iter().map(|b| b ^ 0x36).collect();
        let outer: Vec<u8> = block.iter().map(|b| b ^ 0x5C).collect();
        let inner = self.digest(&[&inner, message]);
        self.digest(&[&outer, &inner])
    }

    fn spun(self, salt: &[u8], password: &str, spins: u32) -> Vec<u8> {
        let password: Vec<u8> = password.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut hash = self.digest(&[salt, &password]);
        for i in 0..spins {
            hash = self.digest(&[&i.to_le_bytes(), &hash]);
        }
        hash
    }
}

fn sized(mut bytes: Vec<u8>, length: usize) -> Vec<u8> {
    bytes.resize(length, 0x36);
    bytes
}

fn padded(bytes: &[u8]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    bytes.resize(bytes.len().div_ceil(16) * 16, 0);
    bytes
}

fn encrypt_blocks(key: &[u8], data: &[u8], iv: Option<&[u8]>) -> Vec<u8> {
    fn run<C: BlockCipherEncrypt + KeyInit>(key: &[u8], data: &[u8], iv: Option<&[u8]>) -> Vec<u8> {
        let cipher = C::new_from_slice(key).unwrap();
        let mut out = padded(data);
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
    match key.len() {
        16 => run::<aes::Aes128>(key, data, iv),
        32 => run::<aes::Aes256>(key, data, iv),
        n => panic!("key length {n}"),
    }
}

fn compound_file(streams: &[(&str, &[u8])]) -> Vec<u8> {
    let mut file = cfb::CompoundFile::create(Cursor::new(vec![])).unwrap();
    for (name, bytes) in streams {
        if let Some((storage, _)) = name
            .rsplit_once('/')
            .filter(|(storage, _)| !storage.is_empty())
        {
            file.create_storage_all(storage).unwrap();
        }
        file.create_stream(name).unwrap().write_all(bytes).unwrap();
    }
    file.flush().unwrap();
    file.into_inner().into_inner()
}

fn size_prefixed(package: &[u8]) -> Vec<u8> {
    (package.len() as u64).to_le_bytes().to_vec()
}

/// `package` encrypted with Agile encryption under `password`.
pub fn agile(package: &[u8], password: &str, hash: Hash, key_bits: usize) -> Vec<u8> {
    let key_bytes = key_bits / 8;
    let hash_size = hash.digest(&[]).len();
    let data_salt = [0x11u8; 16];
    let password_salt = [0x22u8; 16];
    let secret = vec![0x33u8; key_bytes];
    let verifier = [0x44u8; 16];
    let spins = 1000;
    let spun = hash.spun(&password_salt, password, spins);
    let with_password = |block_key: &[u8], data: &[u8]| {
        let key = sized(hash.digest(&[&spun, block_key]), key_bytes);
        STANDARD.encode(encrypt_blocks(&key, data, Some(&password_salt)))
    };
    let verifier_input =
        with_password(&[0xFE, 0xA7, 0xD2, 0x76, 0x3B, 0x4B, 0x9E, 0x79], &verifier);
    let verifier_hash = with_password(
        &[0xD7, 0xAA, 0x0F, 0x6D, 0x30, 0x61, 0x34, 0x4E],
        &hash.digest(&[&verifier]),
    );
    let key_value = with_password(&[0x14, 0x6E, 0x0B, 0xE7, 0xAB, 0xAC, 0xD0, 0xD6], &secret);

    let mut stream = size_prefixed(package);
    for (index, segment) in package.chunks(4096).enumerate() {
        let iv = sized(
            hash.digest(&[&data_salt, &(index as u32).to_le_bytes()]),
            16,
        );
        stream.extend(encrypt_blocks(&secret, segment, Some(&iv)));
    }
    let hmac_key = vec![0x55u8; hash_size];
    let hmac_value = hash.hmac(&hmac_key, &stream);
    let with_secret = |block_key: &[u8], data: &[u8]| {
        let iv = sized(hash.digest(&[&data_salt, block_key]), 16);
        STANDARD.encode(encrypt_blocks(&secret, data, Some(&iv)))
    };
    let encrypted_hmac_key =
        with_secret(&[0x5F, 0xB2, 0xAD, 0x01, 0x0C, 0xB9, 0xE1, 0xF6], &hmac_key);
    let encrypted_hmac_value = with_secret(
        &[0xA0, 0x67, 0x7F, 0x02, 0xB2, 0x2C, 0x84, 0x33],
        &hmac_value,
    );

    let name = hash.name();
    let parameters = format!(
        r#"saltSize="16" blockSize="16" keyBits="{key_bits}" hashSize="{hash_size}" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="{name}""#
    );
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<encryption xmlns="http://schemas.microsoft.com/office/2006/encryption" xmlns:p="http://schemas.microsoft.com/office/2006/keyEncryptor/password"><keyData {parameters} saltValue="{}"/><dataIntegrity encryptedHmacKey="{encrypted_hmac_key}" encryptedHmacValue="{encrypted_hmac_value}"/><keyEncryptors><keyEncryptor uri="http://schemas.microsoft.com/office/2006/keyEncryptor/password"><p:encryptedKey spinCount="{spins}" {parameters} saltValue="{}" encryptedVerifierHashInput="{verifier_input}" encryptedVerifierHashValue="{verifier_hash}" encryptedKeyValue="{key_value}"/></keyEncryptor></keyEncryptors></encryption>"#,
        STANDARD.encode(data_salt),
        STANDARD.encode(password_salt),
    );
    let mut info = vec![4, 0, 4, 0, 0x40, 0, 0, 0];
    info.extend(xml.as_bytes());
    compound_file(&[("/EncryptionInfo", &info), ("/EncryptedPackage", &stream)])
}

/// `package` encrypted with Standard encryption (Office 2007, AES-128).
pub fn standard(package: &[u8], password: &str) -> Vec<u8> {
    let salt = [0x66u8; 16];
    let verifier = [0x77u8; 16];
    let spun = Hash::Sha1.spun(&salt, password, 50_000);
    let last = Hash::Sha1.digest(&[&spun, &0u32.to_le_bytes()]);
    let mut buffer = [0x36u8; 64];
    for (byte, h) in buffer.iter_mut().zip(&last) {
        *byte ^= h;
    }
    let key = Hash::Sha1.digest(&[&buffer])[..16].to_vec();

    let provider: Vec<u8> = "Microsoft Enhanced RSA and AES Cryptographic Provider\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut header = vec![];
    for value in [0x24u32, 0, 0x660E, 0x8004, 128, 0x18, 0, 0] {
        header.extend(value.to_le_bytes());
    }
    header.extend(&provider);
    let mut info = vec![3, 0, 2, 0];
    info.extend(0x24u32.to_le_bytes());
    info.extend((header.len() as u32).to_le_bytes());
    info.extend(&header);
    info.extend(16u32.to_le_bytes());
    info.extend(salt);
    info.extend(encrypt_blocks(&key, &verifier, None));
    info.extend(20u32.to_le_bytes());
    info.extend(encrypt_blocks(&key, &Hash::Sha1.digest(&[&verifier]), None));

    let mut stream = size_prefixed(package);
    stream.extend(encrypt_blocks(&key, package, None));
    compound_file(&[("/EncryptionInfo", &info), ("/EncryptedPackage", &stream)])
}

/// A file protected by rights management: its package comes from the rights
/// management service, so it has no `EncryptionInfo`.
pub fn rights_managed() -> Vec<u8> {
    compound_file(&[
        ("/\u{6}DataSpaces/Version", b"version"),
        ("/\u{6}Primary", b"publishing license"),
        (
            "/EncryptedPackage",
            b"\x10\0\0\0\0\0\0\0sealed by the rights service",
        ),
    ])
}
