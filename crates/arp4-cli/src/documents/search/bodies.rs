//! The bodies of the texts of the index, each once with its identifiers:
//! texts under different headings hold the same body (of 305 real workbooks,
//! 167,000 texts held 80,000), and [`BLOCK`] of them deflated together took
//! under a sixth of what they did written out. What a search asks of a body,
//! whether the pairs of characters of a query follow one another in it and
//! whether it holds the query whole, reads its block once.

use anyhow::Context as _;
use std::io::{Read as _, Write as _};
use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use rusqlite::functions::{Context, FunctionFlags};

use super::analyzer::holds;
use super::*;

/// The bodies stored together: those of one document follow one another,
/// and the hits of a query lie in runs of them. 16 together were a quarter
/// larger, 64 a sixth smaller and twice as long to expand for a hit alone.
const BLOCK: i64 = 32;

/// A body (normalized) and the identifiers in it.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Body(pub String, pub String);

/// The bodies a search or a refresh has read, by their blocks.
#[derive(Clone, Default)]
pub(super) struct Bodies(Arc<Mutex<HashMap<i64, Arc<Vec<Body>>>>>);

impl Bodies {
    /// The blocks kept expanded, about 10 KB each: those that hold a word of
    /// tens of thousands of texts.
    const KEPT: usize = 4096;

    /// The block of the body `id`, which `stored` gives as it is stored
    /// where it was not read before, and the place of the body in it.
    fn block(
        &self,
        id: i64,
        stored: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<(Arc<Vec<Body>>, usize)> {
        let (block, slot) = (id.div_euclid(BLOCK), id.rem_euclid(BLOCK) as usize);
        let mut read = self.0.lock().unwrap_or_else(|held| held.into_inner());
        let bodies = match read.get(&block) {
            Some(bodies) => bodies.clone(),
            None => {
                let mut json = vec![];
                flate2::read::DeflateDecoder::new(&stored()?[..])
                    .read_to_end(&mut json)
                    .context(INVALID)?;
                let bodies: Arc<Vec<Body>> = Arc::new(
                    json.split(|byte| *byte == b'\n')
                        .filter(|line| !line.is_empty())
                        .map(serde_json::from_slice)
                        .collect::<Result<_, _>>()
                        .context(INVALID)?,
                );
                if read.len() >= Self::KEPT {
                    read.clear();
                }
                read.insert(block, bodies.clone());
                bodies
            }
        };
        ensure!(slot < bodies.len(), "{INVALID}");
        Ok((bodies, slot))
    }

    /// What `with` makes of the body of the text `text`; none where the text
    /// left the index.
    pub fn of_text<T>(
        &self,
        db: &Connection,
        text: i64,
        with: impl FnOnce(&Body) -> T,
    ) -> Result<Option<T>> {
        let Some(id) = db
            .prepare_cached("SELECT body FROM texts WHERE id=?1")?
            .query_row([text], |r| r.get::<_, i64>(0))
            .optional()?
        else {
            return Ok(None);
        };
        let (bodies, slot) = self.block(id, || {
            Ok(db
                .prepare_cached("SELECT bodies FROM body_blocks WHERE id=?1")?
                .query_row([id.div_euclid(BLOCK)], |r| r.get(0))?)
        })?;
        Ok(Some(with(&bodies[slot])))
    }

    /// Gives `db` the functions a ranking asks of a body, each of its ID and
    /// the block that holds it ([`BODY_BLOCK`]): `phrased(body,block,text,
    /// keys)` whether it holds the normalized `text` or one of `keys`
    /// ([`holds`]), `identified(body,block,identifier)` whether its
    /// identifiers hold one.
    pub fn register(&self, db: &Connection) -> Result<()> {
        let asked = |bodies: &Self, context: &Context<'_>| {
            bodies
                .block(context.get(0)?, || {
                    Ok(context.get_raw(1).as_blob()?.to_vec())
                })
                .map_err(|error| rusqlite::Error::UserFunctionError(error.into()))
        };
        let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
        let bodies = self.clone();
        db.create_scalar_function("phrased", 4, flags, move |context| {
            let (block, slot) = asked(&bodies, context)?;
            let body = &block[slot].0;
            Ok(body.contains(context.get_raw(2).as_str()?)
                || holds(body, context.get_raw(3).as_str()?))
        })?;
        let bodies = self.clone();
        db.create_scalar_function("identified", 3, flags, move |context| {
            let (block, slot) = asked(&bodies, context)?;
            Ok(block[slot].1.contains(context.get_raw(2).as_str()?))
        })?;
        Ok(())
    }
}

/// SQL that joins the block `b` of the body of the text `t`.
pub(super) fn body_block() -> String {
    format!("CROSS JOIN body_blocks b ON b.id=t.body/{BLOCK}")
}

/// Writes the bodies a refresh adds. A body goes into the block being
/// filled, which is stored once it is full and at [`Writer::store`].
pub(super) struct Writer {
    /// The bodies of the block being filled, a line of JSON each.
    lines: Vec<u8>,
    held: i64,
    block: i64,
}

impl Writer {
    pub fn new(db: &Connection) -> Result<Self> {
        Ok(Self {
            lines: vec![],
            held: 0,
            block: db.query_row("SELECT coalesce(max(id),0)+1 FROM body_blocks", [], |r| {
                r.get(0)
            })?,
        })
    }

    /// The ID of the body `body` with `identifiers`, added where the index
    /// has none of its `digest`.
    pub fn id(
        &mut self,
        db: &Connection,
        digest: &[u8; 16],
        body: &str,
        identifiers: &str,
    ) -> Result<i64> {
        let known = db
            .prepare_cached("SELECT id FROM bodies WHERE digest=?1")?
            .query_row([&digest[..]], |r| r.get(0))
            .optional()?;
        if let Some(id) = known {
            return Ok(id);
        }
        let id = self.block * BLOCK + self.held;
        db.prepare_cached("INSERT INTO bodies(digest,id) VALUES (?1,?2)")?
            .execute(params![&digest[..], id])?;
        serde_json::to_writer(&mut self.lines, &(body, identifiers))?;
        self.lines.push(b'\n');
        self.held += 1;
        if self.held == BLOCK {
            self.store(db)?;
        }
        Ok(id)
    }

    /// Stores the block being filled, if it holds a body. Bodies added after
    /// go into another.
    pub fn store(&mut self, db: &Connection) -> Result<()> {
        if self.held > 0 {
            let mut encoder =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&self.lines)?;
            db.prepare_cached("INSERT INTO body_blocks(id,bodies) VALUES (?1,?2)")?
                .execute(params![self.block, encoder.finish()?])?;
            self.block += 1;
            self.held = 0;
            self.lines.clear();
        }
        Ok(())
    }
}

/// Removes the bodies no text holds, and the blocks none of whose bodies is
/// left. A block keeps the bodies that left it until then.
pub(super) fn delete_unheld(db: &Connection) -> Result<()> {
    db.execute_batch(&format!(
        "DELETE FROM bodies WHERE id NOT IN (SELECT body FROM texts);
         DELETE FROM body_blocks WHERE id NOT IN (SELECT id/{BLOCK} FROM bodies);"
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SQL).unwrap();
        db
    }

    fn add(db: &Connection, writer: &mut Writer, title: i64, body: &str) -> i64 {
        let key = hash(body.as_bytes()).as_bytes()[..16].try_into().unwrap();
        let id = writer.id(db, &key, body, &format!("id-{body}")).unwrap();
        db.execute(
            "INSERT INTO texts(title,body,context) VALUES (?1,?2,0)",
            [title, id],
        )
        .unwrap();
        db.last_insert_rowid()
    }

    fn count(db: &Connection, table: &str) -> i64 {
        db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn texts_share_a_body_and_read_it_from_its_block() {
        let db = index();
        let mut writer = Writer::new(&db).unwrap();
        // One more than a block holds, each under two headings.
        let texts: Vec<(i64, String)> = (0..=BLOCK)
            .flat_map(|at| [(1, at), (2, at)])
            .map(|(title, at)| {
                let body = format!("本文\n{at}");
                (add(&db, &mut writer, title, &body), body)
            })
            .collect();
        writer.store(&db).unwrap();
        assert_eq!(count(&db, "bodies"), BLOCK + 1);
        assert_eq!(count(&db, "body_blocks"), 2);
        let bodies = Bodies::default();
        bodies.register(&db).unwrap();
        for (text, body) in &texts {
            let read = bodies
                .of_text(&db, *text, |read| (read.0.clone(), read.1.clone()))
                .unwrap();
            assert_eq!(read, Some((body.clone(), format!("id-{body}"))));
        }
        assert!(bodies.of_text(&db, 1000, |_| ()).unwrap().is_none());
        let holding = |function: &str| -> Vec<i64> {
            db.prepare(&format!(
                "SELECT t.id FROM texts t {} WHERE {function} ORDER BY t.id",
                body_block()
            ))
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        let last = vec![texts[texts.len() - 2].0, texts[texts.len() - 1].0];
        assert_eq!(
            holding(&format!("phrased(t.body,b.bodies,'\n{BLOCK}','')")),
            last
        );
        assert_eq!(
            holding(&format!("identified(t.body,b.bodies,'id-本文\n{BLOCK}')")),
            last
        );
    }

    #[test]
    fn a_block_goes_with_the_last_of_its_bodies() {
        let db = index();
        let mut writer = Writer::new(&db).unwrap();
        let (first, second) = (
            add(&db, &mut writer, 1, "甲"),
            add(&db, &mut writer, 1, "乙"),
        );
        writer.store(&db).unwrap();
        let removed = |text: i64| {
            db.execute("DELETE FROM texts WHERE id=?1", [text]).unwrap();
            delete_unheld(&db).unwrap();
            (count(&db, "bodies"), count(&db, "body_blocks"))
        };
        assert_eq!(removed(first), (1, 1));
        // The one left is read at its place, and a body added after it goes
        // into a block of its own.
        let mut writer = Writer::new(&db).unwrap();
        let third = add(&db, &mut writer, 1, "甲");
        writer.store(&db).unwrap();
        let bodies = Bodies::default();
        let read = |text| bodies.of_text(&db, text, |body| body.0.clone()).unwrap();
        assert_eq!(read(second).as_deref(), Some("乙"));
        assert_eq!(read(third).as_deref(), Some("甲"));
        assert_eq!(removed(second), (1, 1));
        assert_eq!(removed(third), (0, 0));
    }
}
