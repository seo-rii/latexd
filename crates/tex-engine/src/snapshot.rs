//! Snapshots of the whole engine.
//!
//! A snapshot may be taken between two commands of the main control loop. It
//! shares every unchanged table page with the previous one.

use crate::host::ReadRecord;
use crate::paged::{Paged, PagedImage};
use crate::state::*;

/// A state the engine can return to.
#[derive(Clone)]
pub struct Snapshot {
    pub(crate) mem: PagedImage<Word>,
    pub(crate) org: PagedImage<u32>,
    pub(crate) eqtb: PagedImage<EqEntry>,
    pub(crate) hash: PagedImage<HashEntry>,
    hash_bucket: PagedImage<i32>,
    pub(crate) str_pool: PagedImage<u8>,
    pub(crate) str_start: PagedImage<i32>,
    pub(crate) font_info: PagedImage<Word>,
    /// The engine without its tables, its host and the table of origins.
    pub(crate) rest: Box<Engine>,
}

struct Tables {
    mem: Paged<Word>,
    org: Paged<u32>,
    eqtb: Paged<EqEntry>,
    hash: Paged<HashEntry>,
    hash_bucket: Paged<i32>,
    str_pool: Paged<u8>,
    str_start: Paged<i32>,
    font_info: Paged<Word>,
}

impl Snapshot {
    /// What the job had read at that time.
    pub fn reads(&self) -> &[ReadRecord] {
        &self.rest.reads
    }

    pub fn page_count(&self) -> usize {
        self.rest.pdf.pages.len()
    }

    /// The characters of string number `s`.
    pub(crate) fn string(&self, s: i32) -> impl Iterator<Item = u8> + '_ {
        let (start, end) = (self.str_start.get(s), self.str_start.get(s + 1));
        (start..end).map(|at| self.str_pool.get(at))
    }
}

impl Engine {
    fn take_tables(&mut self) -> Tables {
        Tables {
            mem: std::mem::take(&mut self.mem),
            org: std::mem::take(&mut self.org),
            eqtb: std::mem::take(&mut self.eqtb),
            hash: std::mem::take(&mut self.hash),
            hash_bucket: std::mem::take(&mut self.hash_bucket),
            str_pool: std::mem::take(&mut self.str_pool),
            str_start: std::mem::take(&mut self.str_start),
            font_info: std::mem::take(&mut self.font_info),
        }
    }

    fn put_tables(&mut self, tables: Tables) {
        self.mem = tables.mem;
        self.org = tables.org;
        self.eqtb = tables.eqtb;
        self.hash = tables.hash;
        self.hash_bucket = tables.hash_bucket;
        self.str_pool = tables.str_pool;
        self.str_start = tables.str_start;
        self.font_info = tables.font_info;
    }

    pub fn snapshot(&mut self) -> Snapshot {
        let mut tables = self.take_tables();
        let origins = std::mem::take(&mut self.origins);
        let rest = Box::new(self.clone());
        self.origins = origins;
        let snapshot = Snapshot {
            mem: tables.mem.snapshot(),
            org: tables.org.snapshot(),
            eqtb: tables.eqtb.snapshot(),
            hash: tables.hash.snapshot(),
            hash_bucket: tables.hash_bucket.snapshot(),
            str_pool: tables.str_pool.snapshot(),
            str_start: tables.str_start.snapshot(),
            font_info: tables.font_info.snapshot(),
            rest,
        };
        self.put_tables(tables);
        snapshot
    }

    /// Returns to the state of `snapshot`. The host stays as it is, and so do the
    /// numbers of source positions, because other snapshots may use later ones.
    pub fn restore(&mut self, snapshot: &Snapshot) {
        let mut tables = self.take_tables();
        tables.mem.restore(&snapshot.mem);
        tables.org.restore(&snapshot.org);
        tables.eqtb.restore(&snapshot.eqtb);
        tables.hash.restore(&snapshot.hash);
        tables.hash_bucket.restore(&snapshot.hash_bucket);
        tables.str_pool.restore(&snapshot.str_pool);
        tables.str_start.restore(&snapshot.str_start);
        tables.font_info.restore(&snapshot.font_info);
        let host = std::mem::take(&mut self.host);
        let origins = std::mem::take(&mut self.origins);
        *self = (*snapshot.rest).clone();
        (self.host, self.origins) = (host, origins);
        self.put_tables(tables);
        self.settle_lines();
    }
}
