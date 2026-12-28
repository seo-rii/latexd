//! The entries that the style works on, and which of the database they are.

use std::collections::HashMap;

use crate::auxfile::Citations;
use crate::heap::{Heap, Text};
use crate::report::{Place, Report};

/// The index of `crossref` among the fields. Every style has this field.
pub const CROSSREF: usize = 0;

pub struct Entry {
    pub key: Text,
    /// The function that formats this type. `None` if the style does not know the type.
    pub kind: Option<usize>,
    pub fields: Vec<Option<Text>>,
    pub integers: Vec<i32>,
    pub strings: Vec<Text>,
}

/// An entry while the databases are read.
struct Slot {
    key: Text,
    origin: Origin,
    found: bool,
    kind: Option<usize>,
    /// Empty if the entry has not been found.
    fields: Vec<Option<Text>>,
    /// Number of entries that name this one in their `crossref` field.
    children: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Cited,
    /// Only in the list because of `\citation{*}`.
    All,
    /// Only in the list because an entry refers to it.
    Parent,
}

/// Collects the wanted entries in the order of the citations.
pub struct Collector {
    slots: Vec<Slot>,
    /// Keys in lower case.
    by_key: HashMap<Vec<u8>, usize>,
    /// With `\citation{*}`: keys that were cited after it, and whether they were found.
    late: Vec<(Text, bool)>,
    /// Number of keys before them.
    first_late: usize,
    late_by_key: HashMap<Vec<u8>, usize>,
    want_all: bool,
    fields: usize,
}

/// What to do with an entry of a database.
pub enum Found {
    /// Store it at this place.
    New(usize),
    Repeated,
    Unwanted,
}

impl Collector {
    pub fn new(citations: &Citations, fields: usize, heap: &Heap) -> Self {
        let first = citations.all_after.unwrap_or(citations.keys.len());
        let mut collector = Self {
            slots: Vec::new(),
            by_key: HashMap::new(),
            late: Vec::new(),
            late_by_key: HashMap::new(),
            first_late: first,
            want_all: citations.all_after.is_some(),
            fields,
        };
        for key in &citations.keys[..first] {
            collector.add(heap.text(&key[..]), Origin::Cited);
        }
        for key in &citations.keys[first..] {
            let index = collector.late.len();
            collector
                .late_by_key
                .insert(key.to_ascii_lowercase(), index);
            collector.late.push((heap.text(&key[..]), false));
        }
        collector
    }

    fn add(&mut self, key: Text, origin: Origin) -> usize {
        let index = self.slots.len();
        self.by_key.insert(key.to_ascii_lowercase(), index);
        self.slots.push(Slot {
            key,
            origin,
            found: false,
            kind: None,
            fields: Vec::new(),
            children: 0,
        });
        index
    }

    /// Bytes that all entries need if a style has `more` variables for each entry.
    pub fn size(&self, more: usize) -> usize {
        let one = (self.fields + more) * size_of::<Option<Text>>();
        self.slots.len().saturating_mul(one)
    }

    /// Called for each entry of a database.
    pub fn find(&mut self, key: &[u8], heap: &Heap) -> Found {
        let lower = key.to_ascii_lowercase();
        let index = match self.by_key.get(&lower) {
            Some(&index) => index,
            None if !self.want_all => return Found::Unwanted,
            None => {
                let cited = self.late_by_key.get(&lower).copied();
                if let Some(late) = cited {
                    self.late[late].1 = true;
                }
                let key = match cited {
                    Some(late) => self.late[late].0.clone(),
                    None => heap.text(key),
                };
                self.add(key, Origin::All)
            }
        };
        let slot = &mut self.slots[index];
        if std::mem::replace(&mut slot.found, true) {
            return Found::Repeated;
        }
        if slot.origin == Origin::Parent {
            slot.key = heap.text(key);
        }
        slot.fields.resize(self.fields, None);
        Found::New(index)
    }

    pub fn key(&self, index: usize) -> &Text {
        &self.slots[index].key
    }

    pub fn set_kind(&mut self, index: usize, kind: Option<usize>) {
        self.slots[index].kind = kind;
    }

    pub fn has_field(&self, index: usize, field: usize) -> bool {
        self.field(index, field).is_some()
    }

    fn field(&self, index: usize, field: usize) -> Option<&Text> {
        self.slots[index].fields.get(field)?.as_ref()
    }

    pub fn set_field(&mut self, index: usize, field: usize, value: Text) {
        if field == CROSSREF {
            let lower = value.to_ascii_lowercase();
            let parent = match self.by_key.get(&lower) {
                Some(&parent) => Some(parent),
                None if self.want_all => None,
                None => Some(self.add(value.clone(), Origin::Parent)),
            };
            if let Some(parent) = parent {
                self.slots[parent].children += 1;
            }
        }
        self.slots[index].fields[field] = Some(value);
    }

    fn parent(&self, index: usize) -> Option<usize> {
        let name = self.field(index, CROSSREF)?;
        let name = name.to_ascii_lowercase();
        self.by_key.get(&name).copied().or_else(|| {
            // If the parent is not in the databases but has been cited after
            // `\citation{*}`, BibTeX takes the entry that has its place in the list.
            let place = self.first_late + self.late_by_key.get(&name)?;
            (place < self.slots.len()).then_some(place)
        })
    }

    /// The key of a parent, written as in the `.aux` file if it is there.
    fn cited_key(&self, name: &Text) -> Text {
        let lower = name.to_ascii_lowercase();
        let known = self.by_key.get(&lower).map(|&index| &self.slots[index].key);
        let late = self
            .late_by_key
            .get(&lower)
            .map(|&index| &self.late[index].0);
        known.or(late).unwrap_or(name).clone()
    }

    /// Entries take the fields that they lack from the entry in their `crossref`.
    fn inherit(&mut self) {
        for index in 0..self.slots.len() {
            let Some(parent) = self.parent(index) else {
                continue;
            };
            for field in CROSSREF + 1..self.fields {
                if !self.has_field(index, field) {
                    self.slots[index].fields[field] = self.field(parent, field).cloned();
                }
            }
        }
    }

    fn is_listed(&self, index: usize, min_crossrefs: usize) -> bool {
        let slot = &self.slots[index];
        slot.origin != Origin::Parent || slot.children >= min_crossrefs
    }

    fn check_references(&mut self, min_crossrefs: usize, report: &mut Report) {
        for index in 0..self.slots.len() {
            let Some(name) = self.field(index, CROSSREF).cloned() else {
                continue;
            };
            let parent = self.parent(index);
            let cited = self.cited_key(&name);
            let name = parent.map_or(&cited, |parent| &self.slots[parent].key);
            let refers = |start: &str, end: &str| {
                let key = &self.slots[index].key;
                let mut text = [start.as_bytes(), key, b"\"\nrefers to entry \"", name].concat();
                text.extend_from_slice(end.as_bytes());
                text
            };
            let mut value = None;
            match parent.filter(|&parent| self.slots[parent].found) {
                None => {
                    let start = "A bad cross reference---entry \"";
                    let text = refers(start, "\", which doesn't exist");
                    report.error(&text, Place::None);
                }
                Some(parent) => {
                    if self.has_field(parent, CROSSREF) {
                        let start = "you've nested cross references--entry \"";
                        let text = refers(start, "\", which also refers to something");
                        report.warning(&text, Place::None);
                    }
                    if self.is_listed(parent, min_crossrefs) {
                        value = Some(cited.clone());
                    }
                }
            }
            self.slots[index].fields[CROSSREF] = value;
        }
    }

    /// The entries for the style. `integers` and `strings` are the numbers of its
    /// variables.
    pub fn finish(
        mut self,
        min_crossrefs: usize,
        (integers, strings): (usize, usize),
        heap: &Heap,
        report: &mut Report,
    ) -> Vec<Entry> {
        self.inherit();
        self.check_references(min_crossrefs, report);
        let not_found = |key: &[u8], report: &mut Report| {
            let text = [b"I didn't find a database entry for \"", key, b"\""].concat();
            report.warning(&text, Place::None);
        };
        let empty = heap.text(&b""[..]);
        let mut entries = Vec::new();
        for index in 0..self.slots.len() {
            if !self.slots[index].found {
                not_found(&self.slots[index].key, report);
            } else if self.is_listed(index, min_crossrefs) {
                let slot = &mut self.slots[index];
                entries.push(Entry {
                    key: slot.key.clone(),
                    kind: slot.kind,
                    fields: std::mem::take(&mut slot.fields),
                    integers: vec![0; integers],
                    strings: vec![empty.clone(); strings],
                });
            }
        }
        for (key, found) in &self.late {
            if !found {
                not_found(key, report);
            }
        }
        entries
    }
}
