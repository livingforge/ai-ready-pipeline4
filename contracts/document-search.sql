-- Disposable local search index; canonical documents remain under documents/.
CREATE TABLE IF NOT EXISTS documents (
    -- What the passages name the document by.
    number INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    -- The folder the document is in, of `folders`; null for none.
    folder INTEGER,
    fingerprint TEXT NOT NULL,
    state TEXT NOT NULL,
    refs TEXT NOT NULL,
    -- The project path of its original.
    source TEXT NOT NULL,
    -- What its passages were made of, without what places the document, and
    -- its name: a document of the same content takes the passages of one
    -- indexed before instead of being read again.
    content TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS documents_content ON documents(content);
CREATE TABLE IF NOT EXISTS metadata (
    signature TEXT NOT NULL,
    failed TEXT NOT NULL,
    refreshed_unix INTEGER NOT NULL,
    corpus_revision TEXT NOT NULL,
    indexed_documents INTEGER NOT NULL,
    -- The hash of the names, sizes and modification times of the files the
    -- refresh read; a search refreshes the index first when they differ.
    files TEXT NOT NULL
);
-- Each folder documents are in, once: the part of their IDs before the name.
CREATE TABLE IF NOT EXISTS folders (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE
);
-- Each heading the passages are under, once: the passage's title without
-- the folders of its document, which `paths` holds. `headings` indexes it.
CREATE TABLE IF NOT EXISTS titles (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL UNIQUE
);
-- The headings of each table the passages are rows of, once. `headers`
-- indexes them.
CREATE TABLE IF NOT EXISTS contexts (
    id INTEGER PRIMARY KEY,
    context TEXT NOT NULL UNIQUE
);
-- Each text the passages hold, once: copies of a document and rows a table
-- repeats share one, and one row of `terms`, `pairs`, `text_pairs` and
-- `text_names` (their rowid is the text's ID). A text is its heading (of
-- `titles`), its body (of `bodies`) and the headers of its table (of
-- `contexts`).
CREATE TABLE IF NOT EXISTS texts (
    id INTEGER PRIMARY KEY,
    title INTEGER NOT NULL,
    body INTEGER NOT NULL,
    context INTEGER NOT NULL,
    UNIQUE (body, title, context)
);
-- Each body of a text with its identifiers, once: rows under different
-- headings hold the same (`digest` is of both). The ID gives the block of
-- `body_blocks` that holds it and its place there.
CREATE TABLE IF NOT EXISTS bodies (
    digest BLOB PRIMARY KEY NOT NULL,
    id INTEGER NOT NULL
) WITHOUT ROWID;
-- The bodies, those added one after another together, deflate-compressed: a
-- line of JSON each, the body (normalized) and its identifiers. A search
-- reads the blocks of the texts it asks whether they hold a run of pairs of
-- characters or the query whole. A block keeps the bodies that left the
-- index until all have.
CREATE TABLE IF NOT EXISTS body_blocks (
    id INTEGER PRIMARY KEY,
    bodies BLOB NOT NULL
);
-- The passages of a document under the same heading and table headers: the
-- first of them and their number. Where a query is held by the heading, the
-- headers or the folder alone, the group is one hit and its passages are
-- not read.
CREATE TABLE IF NOT EXISTS groups (
    id INTEGER PRIMARY KEY,
    document INTEGER NOT NULL,
    title INTEGER NOT NULL,
    context INTEGER NOT NULL,
    first INTEGER NOT NULL,
    passages INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS groups_document ON groups(document);
CREATE TABLE IF NOT EXISTS passages (
    id INTEGER PRIMARY KEY,
    document INTEGER NOT NULL,
    text INTEGER NOT NULL,
    -- Null where the model was not at hand when the index was made.
    vector INTEGER,
    -- Where the passage as returned is: its block and its place there.
    block INTEGER NOT NULL,
    slot INTEGER NOT NULL,
    repetition_group INTEGER NOT NULL,
    -- Of `groups`.
    heading_group INTEGER NOT NULL,
    -- The formats the characters of its text are in, of `format_sets`; null
    -- for none.
    format_set INTEGER,
    -- The values of format properties its text shows, of `format_values`;
    -- null for none.
    format_values INTEGER
);
CREATE INDEX IF NOT EXISTS passages_document ON passages(document, heading_group);
CREATE INDEX IF NOT EXISTS passages_text ON passages(text);
-- The passages as returned, JSON: those of a document that follow one
-- another, a line each, deflate-compressed together. A table row repeats its
-- keys, sheet and headers for every cell, and the rows of a table one
-- another's; only the blocks of returned hits are expanded. A passage leaves
-- out its document's ID and the path of its original, which `documents`
-- holds, and starts its title after the ID: documents of the same content
-- share their blocks. A source names a cell by its sheet and how far it is
-- from the cell before, and a format by its place in `formats`, a JSON array
-- of IDs of `formats` (the formats of the block's documents).
CREATE TABLE IF NOT EXISTS blocks (
    id INTEGER PRIMARY KEY,
    passages BLOB NOT NULL,
    formats TEXT NOT NULL
);
-- Each format of indexed characters once, as JSON: the effective font of a
-- cell or shape text where they are and the emphasis they show.
CREATE TABLE IF NOT EXISTS formats (
    id INTEGER PRIMARY KEY,
    format TEXT NOT NULL UNIQUE
);
-- The formats the characters of a passage's text are in, as a JSON array of
-- IDs of `formats`, in order. Each set once: the rows of a table are in the
-- same few formats.
CREATE TABLE IF NOT EXISTS format_sets (
    id INTEGER PRIMARY KEY,
    formats TEXT NOT NULL UNIQUE
);
-- The values of format properties the characters of a passage's text show,
-- with the cells that show each, as JSON ([property, value, cells] each); a
-- cell that continues from an earlier fragment is counted there. Each once:
-- 340,000 passages of real workbooks showed 441.
CREATE TABLE IF NOT EXISTS format_values (
    id INTEGER PRIMARY KEY,
    counts TEXT NOT NULL UNIQUE
);
-- The vector the search model gives each text read with its headings, once
-- (`digest` is of what the model read): 256 signed bytes, scaled so that the
-- largest is 127 or -127. Empty while the document it was first read in is
-- being indexed.
CREATE TABLE IF NOT EXISTS vectors (
    id INTEGER PRIMARY KEY,
    digest BLOB NOT NULL UNIQUE,
    vector BLOB NOT NULL
);
-- The words of each text's body. The body comes first: an entry of the
-- first column carries no mark of its column. `title` and `context` are
-- empty: a text's heading and table headers are indexed once each, in
-- `headings` and `headers`, not with every text under them; these indexes
-- share the columns, so that one expression of a query term's words asks
-- any of them.
CREATE VIRTUAL TABLE IF NOT EXISTS terms USING fts5(body, title, context,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 0');
-- What each text is under, a token each (the rowid is the text's ID): its
-- heading (`h` and its ID), the headers of its table (`c`) and the folders
-- whose documents hold it (`f`), so that the index finds the texts that
-- hold part of a query under names that hold the rest. In `terms` they
-- counted in the length of the row, which BM25 weighs its words against:
-- a text under many folders ranked lower for them. A folder stays after its
-- documents let go of the text: the row then names a folder too many, which
-- a search looks past.
CREATE VIRTUAL TABLE IF NOT EXISTS text_names USING fts5(names,
    content = '', contentless_delete = 1, detail = none,
    tokenize = 'unicode61 remove_diacritics 0');
-- The pairs of characters of each text's body, each once, without positions
-- (the rowid is the text's ID): the pairs, which make most of the tokens,
-- took three times the room with them. Where a query's pairs must follow one
-- another, the texts that hold them all are read to tell. A character no
-- pair begins with is a token of its own, and so is a kanji pair across
-- okurigana.
CREATE VIRTUAL TABLE IF NOT EXISTS pairs USING fts5(grams,
    content = '', contentless_delete = 1, detail = none,
    tokenize = 'unicode61 remove_diacritics 0');
-- The number of pairs of characters and of words of each text's body (the
-- id is the text's ID): its length, as the cost of what it holds reckons it.
CREATE TABLE IF NOT EXISTS text_pairs (
    id INTEGER PRIMARY KEY,
    pairs INTEGER NOT NULL,
    words INTEGER NOT NULL
);
-- Each heading (the rowid is its ID in `titles`): its words in `title` and
-- its pairs of characters. A passage holds a query term its text, its
-- heading, the headers of its table or its document's folder holds.
CREATE VIRTUAL TABLE IF NOT EXISTS headings USING fts5(grams, title, body, context,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 0');
-- The headers of each table (the rowid is their ID in `contexts`): their
-- words in `context` and their pairs of characters.
CREATE VIRTUAL TABLE IF NOT EXISTS headers USING fts5(grams, title, body, context,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 0');
-- The names of each folder (the rowid is the folder's ID): their words in
-- `title` and their pairs of characters. In the texts the names would keep
-- the copies of a file in two folders from sharing theirs.
CREATE VIRTUAL TABLE IF NOT EXISTS paths USING fts5(grams, title, body, context,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 0');
