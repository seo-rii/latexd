//! Objects with names: `pdf:obj`, `pdf:put`, `pdf:stream` and what refers to them.

use std::sync::Arc;

use super::value::{Dict, Reader, Value};
use super::{Outcome, SpecialResult};
use crate::host::FileKind;
use crate::pdf::output::bp;
use crate::pdf::page::{Bytes, Page};
use crate::pdf::writer::{number, text_string};
use crate::pdfstate::{FilePart, Object, RawObject, Spec};
use crate::state::Engine;

/// What `@name` stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Named {
    pub object: i32,
    /// False as long as the name was only used.
    pub defined: bool,
    /// `pdf:close` ends the changes of an object.
    pub closed: bool,
}

/// Entries of dictionaries that hold text for the reader. Specials are UTF-8.
const TEXT_KEYS: [&str; 11] = [
    "Title", "Author", "Subject", "Keywords", "Creator", "Producer", "Contents", "Subj", "TU", "T",
    "TM",
];

/// Changes the texts for the reader from UTF-8 to a form that PDF knows.
pub fn convert_texts(value: &mut Value) {
    value.visit(&mut |value| {
        let Value::Dict(dict) = value else { return };
        for (key, entry) in &mut dict.0 {
            if TEXT_KEYS.iter().any(|text| text.as_bytes() == &**key)
                && let Some(text) = entry.decoded()
                && !text.is_ascii()
                && let Ok(text) = std::str::from_utf8(&text)
            {
                *entry = Value::String(text_string(text).into_bytes().into());
            }
        }
    });
}

fn raw_object(value: &Value) -> Object {
    Object::Raw(Arc::new(RawObject {
        stream: None,
        data: value.bytes(),
        file: None,
    }))
}

impl Engine {
    // --- names ---------------------------------------------------------------------

    /// The object of `@name`. It may be defined later.
    pub(super) fn object_of(&mut self, name: &[u8]) -> i32 {
        let this_page = self.ship.total_pages + 1;
        let text = std::str::from_utf8(name).unwrap_or_default();
        let page = match text {
            "thispage" => Some(this_page),
            "prevpage" => Some(this_page - 1),
            "nextpage" => Some(this_page + 1),
            _ => text
                .strip_prefix("page")
                .and_then(|digits| digits.parse().ok()),
        };
        if let Some(page @ 1..) = page {
            return self.pdf.page_object(page);
        }
        if text == "resources" {
            if let Some(object) = self.pdf.special.page.frame.resources_object {
                return object;
            }
            let object = self.pdf.new_object(Object::Reserved);
            self.pdf.special.page.frame.resources_object = Some(object);
            return object;
        }
        if let Some(named) = self.pdf.special.names.get(name) {
            return named.object;
        }
        let part = match text {
            "catalog" => Some(FilePart::Catalog),
            "pages" => Some(FilePart::Pages),
            "names" => Some(FilePart::Names),
            "docinfo" => Some(FilePart::Info),
            _ => None,
        };
        let object = self
            .pdf
            .new_object(part.map_or(Object::Reserved, Object::Part));
        self.set_name(name, object, part.is_some());
        object
    }

    pub(super) fn set_name(&mut self, name: &[u8], object: i32, defined: bool) {
        let named = Named {
            object,
            defined,
            closed: false,
        };
        Arc::make_mut(&mut self.pdf.special.names).insert(name.into(), named);
    }

    /// The object for a new definition of a name.
    pub(super) fn define_name(&mut self, name: &[u8]) -> SpecialResult<i32> {
        let object = self.object_of(name);
        let Some(&Named { defined: false, .. }) = self.pdf.special.names.get(name) else {
            return Err(format!("@{} is already defined", String::from_utf8_lossy(name)).into());
        };
        self.set_name(name, object, true);
        Ok(object)
    }

    /// Replaces the names in a value by references and positions.
    pub(super) fn resolve(&mut self, mut value: Value) -> Value {
        value.visit(&mut |value| {
            let Value::Named(name) = value else { return };
            *value = match &**name {
                b"xpos" => Value::word(number(self.position().0, 4)),
                b"ypos" => Value::word(number(self.position().1, 4)),
                name => Value::Object(self.object_of(name)),
            };
        });
        value
    }

    /// The current point in PDF units from the lower left corner of the page.
    fn position(&mut self) -> (f64, f64) {
        let (h, v) = self.transformed_point(self.ship.cur_h, self.ship.cur_v);
        let height = self.page_size_in_specials().1;
        (bp(h), bp(height.wrapping_sub(v)))
    }

    pub(super) fn read_value(&mut self, reader: &mut Reader) -> SpecialResult<Value> {
        let value = reader.value().ok_or("a PDF object is missing or wrong")?;
        Ok(self.resolve(value))
    }

    /// Reads a dictionary whose texts are for the reader.
    pub(super) fn read_dict(&mut self, reader: &mut Reader) -> SpecialResult<Dict> {
        let mut value = self.read_value(reader)?;
        convert_texts(&mut value);
        match value {
            Value::Dict(dict) => Ok(dict),
            _ => Err("a dictionary is missing".into()),
        }
    }

    // --- the commands ----------------------------------------------------------------

    /// `pdf:obj @name value`
    pub(super) fn object_special(&mut self, reader: &mut Reader) -> Outcome {
        let name = reader.object_name().ok_or("the name is missing")?;
        let value = self.read_value(reader)?;
        let object = self.define_name(&name)?;
        self.set_object(object, raw_object(&value));
        Ok(())
    }

    pub(super) fn set_object(&mut self, number: i32, object: Object) {
        if let Some(place) = self.pdf.object_mut(number) {
            *place = object;
        }
    }

    /// `pdf:stream @name (text) <<...>>` and `pdf:fstream @name (file) <<...>>`
    pub(super) fn stream_special(&mut self, reader: &mut Reader, from_file: bool) -> Outcome {
        let name = reader.object_name().ok_or("the name is missing")?;
        let text = reader.value().and_then(|value| value.decoded());
        let text = text.ok_or("a string is missing")?;
        let mut dict = match reader.is_empty() {
            true => Dict::default(),
            false => match self.read_value(reader)? {
                Value::Dict(dict) => dict,
                _ => return Err("a dictionary is missing".into()),
            },
        };
        dict.remove("Length");
        let (mut data, mut file) = (Bytes::from(text), None);
        if from_file {
            let path = String::from_utf8_lossy(&data).trim().to_owned();
            let found = self.host_file(&path, FileKind::Tex);
            data = found
                .ok_or_else(|| format!("cannot open the file {path}"))?
                .data;
            file = Some(path.as_str().into());
        }
        let object = self.define_name(&name)?;
        let raw = RawObject {
            stream: Some(dict.entries().into()),
            data,
            file,
        };
        self.set_object(object, Object::Raw(Arc::new(raw)));
        Ok(())
    }

    /// `pdf:put @name value...`: more elements for an array, or more entries for a
    /// dictionary or a stream.
    pub(super) fn put_special(&mut self, reader: &mut Reader) -> Outcome {
        let name = reader.object_name().ok_or("the name is missing")?;
        match &*name {
            b"resources" => {
                let dict = self.plain_dict(reader)?;
                self.add_resources(dict);
                return Ok(());
            }
            b"thispage" => {
                let dict = self.read_dict(reader)?;
                self.pdf.special.page.attr.merge(dict, false);
                return Ok(());
            }
            b"pages" => {
                let dict = self.plain_dict(reader)?;
                self.pdf.special.pages_attr.merge(dict, false);
                return Ok(());
            }
            b"catalog" => return self.docview_special(reader),
            b"docinfo" => return self.docinfo_special(reader),
            b"names" => {
                let dict = self.plain_dict(reader)?;
                merge_entries(&mut self.pdf.names, dict, false);
                return Ok(());
            }
            _ => {}
        }
        let unknown = || format!("@{} cannot be changed", String::from_utf8_lossy(&name));
        let named = self.pdf.special.names.get(&name).copied();
        let Some(named) = named.filter(|named| named.defined && !named.closed) else {
            return Err(unknown().into());
        };
        let mut added = Vec::new();
        while !reader.is_empty() {
            added.push(self.read_value(reader)?);
        }
        self.add_to_object(named.object, added)
            .ok_or_else(|| unknown().into())
    }

    pub(super) fn plain_dict(&mut self, reader: &mut Reader) -> SpecialResult<Dict> {
        match self.read_value(reader)? {
            Value::Dict(dict) => Ok(dict),
            _ => Err("a dictionary is missing".into()),
        }
    }

    /// `None` if the object is not of the right type.
    fn add_to_object(&mut self, number: i32, added: Vec<Value>) -> Option<()> {
        if let Some(Object::Raw(raw)) = self.pdf.object_mut(number) {
            let raw = Arc::make_mut(raw);
            if let Some(entries) = &raw.stream {
                let mut dict = Dict::from_entries(entries);
                dict.merge(only_dict(added)?, false);
                dict.remove("Length");
                raw.stream = Some(dict.entries().into());
            } else if let Some(array) = raw.data.strip_suffix(b"]") {
                let mut data = array.to_vec();
                for value in added {
                    data.push(b' ');
                    value.write(&mut data);
                }
                data.push(b']');
                raw.data = data.into();
            } else if let Value::Dict(mut dict) = Reader::new(&raw.data).value()? {
                dict.merge(only_dict(added)?, false);
                raw.data = Value::Dict(dict).bytes();
            } else {
                return None;
            }
            return Some(());
        }
        // An annotation can be changed as long as its page is not finished.
        let mut annotations = self.pdf.page.annotations.iter_mut();
        let annotation = annotations.find(|annotation| annotation.object == number)?;
        let entries = match &mut annotation.spec {
            Spec::Annotation { data, .. } => data,
            Spec::Link { attr, .. } => attr.get_or_insert_default(),
            _ => return None,
        };
        let mut dict = Dict::from_entries(entries);
        dict.merge(only_dict(added)?, false);
        *entries = dict.entries().into();
        Some(())
    }

    /// `pdf:close @name`
    pub(super) fn close_special(&mut self, reader: &mut Reader) -> Outcome {
        let name = reader.object_name().ok_or("the name is missing")?;
        match Arc::make_mut(&mut self.pdf.special.names).get_mut(&name) {
            Some(named) if named.defined => {
                named.closed = true;
                Ok(())
            }
            _ => Err("this object is not defined".into()),
        }
    }

    pub(super) fn docinfo_special(&mut self, reader: &mut Reader) -> Outcome {
        let mut dict = self.read_dict(reader)?;
        // The driver writes no empty texts.
        dict.0
            .retain(|(_, value)| value.decoded().is_none_or(|text| !text.is_empty()));
        merge_entries(&mut self.pdf.info, dict, false);
        Ok(())
    }

    pub(super) fn docview_special(&mut self, reader: &mut Reader) -> Outcome {
        let mut dict = self.read_dict(reader)?;
        // The name trees have a place of their own.
        if let Some(Value::Dict(names)) = dict.remove("Names") {
            merge_entries(&mut self.pdf.names, names, false);
        }
        merge_entries(&mut self.pdf.catalog, dict, true);
        Ok(())
    }

    /// `pdf:names /Category (key) value` or `pdf:names /Category [(key) value ...]`
    pub(super) fn names_special(&mut self, reader: &mut Reader) -> Outcome {
        let Some(Value::Name(category)) = reader.value() else {
            return Err("the name of the tree is missing".into());
        };
        let mut pairs = Vec::new();
        if reader.peek() == Some(b'[') {
            let Value::Array(items) = self.read_value(reader)? else {
                return Err("the names are missing".into());
            };
            let mut items = items.into_iter();
            while let (Some(key), Some(value)) = (items.next(), items.next()) {
                pairs.push((key, value));
            }
        } else {
            pairs.push((self.read_value(reader)?, self.read_value(reader)?));
        }
        for (key, value) in pairs {
            let key = key.decoded().ok_or("the key is not a string")?;
            if &*category == b"Dests" {
                self.add_destination(&key, value)?;
            } else {
                self.add_to_name_tree(&category, &key, value)?;
            }
        }
        Ok(())
    }

    fn add_to_name_tree(&mut self, category: &[u8], key: &[u8], value: Value) -> Outcome {
        let mut trees = Dict::from_entries(&self.pdf.names);
        let text = std::str::from_utf8(category).unwrap_or_default();
        let mut names = match trees.remove(text) {
            Some(Value::Dict(mut tree)) => match tree.remove("Names") {
                Some(Value::Array(names)) => names,
                _ => Vec::new(),
            },
            None => Vec::new(),
            _ => return Err("this tree is an object of its own".into()),
        };
        // The keys of a tree are sorted.
        let keys: Vec<Vec<u8>> = names.iter().step_by(2).filter_map(Value::decoded).collect();
        let at = keys.partition_point(|other| &**other < key);
        if keys.get(at).is_some_and(|other| other == key) {
            return Err("this key is already defined".into());
        }
        names.splice(2 * at..2 * at, [Value::string(key), value]);
        let tree = Dict(vec![(b"Names"[..].into(), Value::Array(names))]);
        trees.set(category, Value::Dict(tree));
        self.pdf.names = trees.entries();
        Ok(())
    }

    // --- resources -----------------------------------------------------------------

    /// `pdf:pageresources`: also for all following pages.
    pub(super) fn page_resources_special(&mut self, reader: &mut Reader) -> Outcome {
        let dict = self.plain_dict(reader)?;
        self.pdf.special.resources = dict.clone();
        self.add_resources(dict);
        Ok(())
    }

    /// Adds entries to the categories of the resources.
    pub(super) fn add_resources(&mut self, dict: Dict) {
        let mut resources = std::mem::take(&mut self.pdf.special.page.frame.resources);
        for (category, new) in dict.0 {
            let old = resources.0.iter_mut().find(|(name, _)| *name == category);
            match (old, new) {
                (None, new) => resources.0.push((category, new)),
                (Some((_, Value::Dict(old))), Value::Dict(new)) => old.merge(new, false),
                (Some((_, Value::Object(object))), new) => {
                    // An object has the entries of a category, and it gets the new ones.
                    let entries = self.entries_of(&new);
                    self.add_to_object(*object, vec![Value::Dict(entries)]);
                }
                (Some((_, old @ Value::Dict(_))), Value::Object(object)) => {
                    let entries = std::mem::replace(old, Value::Object(object));
                    self.add_to_object(object, vec![entries]);
                }
                (Some((_, old)), new) => *old = new,
            }
        }
        self.pdf.special.page.frame.resources = resources;
    }

    /// The entries of a dictionary, which may be an object.
    fn entries_of(&self, value: &Value) -> Dict {
        let found = match value {
            Value::Dict(dict) => Some(dict.clone()),
            Value::Object(object) => match self.pdf.object(*object) {
                Some(Object::Raw(raw)) => Reader::new(&raw.data).dict(),
                _ => None,
            },
            _ => None,
        };
        found.unwrap_or_default()
    }

    /// Gives the resources of the current page or form to its contents.
    pub(super) fn store_resources(&mut self, page: &mut Page) {
        let frame = std::mem::take(&mut self.pdf.special.page.frame);
        page.resources_object = frame.resources_object;
        let mut resources = frame.resources;
        resources.remove("ProcSet");
        // The page uses fonts and objects of its own in the same categories.
        for (category, place) in [
            ("Font", &mut page.more_fonts),
            ("XObject", &mut page.more_objects),
        ] {
            if let Some(value) = resources.remove(category) {
                *place = Some(self.entries_of(&value).entries().into());
            }
        }
        if !resources.0.is_empty() {
            page.resources = Some(resources.entries().into());
        }
    }

    pub(super) fn use_color_space(&mut self, object: i32) {
        let space = Dict(vec![(
            format!("XC{object}").into_bytes().into(),
            Value::Object(object),
        )]);
        self.add_resources(Dict(vec![(b"ColorSpace"[..].into(), Value::Dict(space))]));
    }

    // --- the file --------------------------------------------------------------------

    /// `pdf:trailerid [(16 bytes) (16 bytes)]`
    pub(super) fn trailer_id_special(&mut self, reader: &mut Reader) -> Outcome {
        let wrong = "two strings with 16 bytes are missing";
        let Some(Value::Array(ids)) = reader.value() else {
            return Err(wrong.into());
        };
        let long = |id: &Value| id.decoded().is_some_and(|id| id.len() == 16);
        if ids.len() != 2 || !ids.iter().all(long) {
            return Err(wrong.into());
        }
        self.pdf.special.file_id = Some(Value::Array(ids).bytes());
        Ok(())
    }

    /// `pdf:mapline` and `pdf:mapfile`. The driver has an own format of the lines, in
    /// which the encoding comes before the file.
    pub(super) fn map_special(&mut self, reader: &mut Reader, is_file: bool) -> Outcome {
        let text = String::from_utf8_lossy(reader.rest()).trim().to_owned();
        let (mode, rest) = match text.chars().next() {
            Some(mode @ ('+' | '-' | '=')) => (mode, text[1..].trim_start()),
            Some(_) => ('=', text.as_str()),
            None => return Err("the text is missing".into()),
        };
        self.pdf.map_changes.push((is_file, mode, rest.to_owned()));
        Ok(())
    }
}

/// The dictionary if there is exactly one.
fn only_dict(mut values: Vec<Value>) -> Option<Dict> {
    match (values.pop(), values.is_empty()) {
        (Some(Value::Dict(dict)), true) => Some(dict),
        _ => None,
    }
}

/// Adds entries to a dictionary that is kept as text.
fn merge_entries(text: &mut Vec<u8>, added: Dict, deep: bool) {
    let mut dict = Dict::from_entries(text);
    dict.merge(added, deep);
    *text = dict.entries();
}
