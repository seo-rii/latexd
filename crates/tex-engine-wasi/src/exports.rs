//! The functions of the WebAssembly module.
//!
//! The caller gets a buffer from `allocate`, fills it and passes it on; the function
//! that takes a buffer frees it. Every function that can fail returns 0 when it has
//! worked. Its answer, or the message of the error, is at `answer_start` and
//! `answer_length` until the next call. After a trap the instance is not usable.

use std::cell::RefCell;

use serde::Serialize;
use tex_engine::{Engine, FileKind, HostFile};

use crate::document::{Document, Outside};
use crate::files::{Project, kind_name};
use crate::packed;

#[link(wasm_import_module = "tex_files")]
unsafe extern "C" {
    /// Looks for a file and returns the length of its message for
    /// [`packed::tex_file`], or -1 if there is no such file.
    fn find_file(kind: *const u8, kind_length: usize, name: *const u8, name_length: usize) -> i32;
    /// Writes the message of the file that was found last.
    fn take_file(target: *mut u8);
    /// 1 if the build should pause.
    fn should_pause() -> i32;
}

struct Worker;

impl Outside for Worker {
    fn tex_file(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        let kind = kind_name(kind);
        // SAFETY: the pointers and lengths describe strings that live during the call.
        let length = unsafe { find_file(kind.as_ptr(), kind.len(), name.as_ptr(), name.len()) };
        let mut message = vec![0; usize::try_from(length).ok()?];
        // SAFETY: the buffer has the length that `find_file` asked for.
        unsafe { take_file(message.as_mut_ptr()) };
        match packed::tex_file(message) {
            Ok(file) => Some(file),
            // A trap: the worker reports the text and starts a new instance.
            Err(error) => panic!("{name}: {error}"),
        }
    }

    fn pause(&mut self) -> bool {
        // SAFETY: the import has no arguments and no conditions.
        unsafe { should_pause() != 0 }
    }
}

#[derive(Default)]
struct State {
    project: Project,
    document: Option<Document>,
    answer: Vec<u8>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

type Answer = Result<Vec<u8>, String>;

fn answer(work: impl FnOnce(&mut State) -> Answer) -> i32 {
    STATE.with_borrow_mut(|state| {
        let result = work(state);
        let failed = i32::from(result.is_err());
        state.answer = result.unwrap_or_else(String::into_bytes);
        failed
    })
}

fn with_document(work: impl FnOnce(&mut Document) -> Answer) -> i32 {
    answer(|state| work(state.document.as_mut().ok_or("no document is open")?))
}

fn json(value: &impl Serialize) -> Answer {
    serde_json::to_vec(value).map_err(|error| error.to_string())
}

fn text(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|_| "a text that is not UTF-8".to_owned())
}

/// Takes over a buffer of `allocate`.
///
/// # Safety
/// `start` and `length` must belong to a buffer that was not passed on before.
unsafe fn owned(start: *mut u8, length: usize) -> Vec<u8> {
    // SAFETY: `allocate` made the buffer from a boxed slice with this length.
    unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(start, length)) }.into_vec()
}

#[unsafe(no_mangle)]
pub extern "C" fn allocate(length: usize) -> *mut u8 {
    Box::into_raw(vec![0_u8; length].into_boxed_slice()).cast()
}

#[unsafe(no_mangle)]
pub extern "C" fn answer_start() -> *const u8 {
    STATE.with_borrow(|state| state.answer.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn answer_length() -> usize {
    STATE.with_borrow(|state| state.answer.len())
}

/// Answers with the key that the format file must have.
#[unsafe(no_mangle)]
pub extern "C" fn format_key() -> i32 {
    answer(|_| Ok(Engine::format_key().into_bytes()))
}

/// Opens a document: [`crate::Settings`] as JSON and the format, compressed or not.
/// The files of the project stay.
///
/// # Safety
/// Both buffers must come from `allocate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn open_document(
    settings: *mut u8,
    settings_length: usize,
    format: *mut u8,
    format_length: usize,
) -> i32 {
    // SAFETY: see above.
    let (settings, format) = unsafe {
        (
            owned(settings, settings_length),
            owned(format, format_length),
        )
    };
    answer(|state| {
        // The old session may be large.
        state.document = None;
        let settings = serde_json::from_slice(&settings).map_err(|error| error.to_string())?;
        let format = packed::unpack(format).map_err(|error| format!("LaTeX format: {error}"))?;
        let project = state.project.clone();
        state.document = Some(Document::new(settings, &format, project, Box::new(Worker))?);
        Ok(Vec::new())
    })
}

/// # Safety
/// Both buffers must come from `allocate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn set_file(
    name: *mut u8,
    name_length: usize,
    data: *mut u8,
    data_length: usize,
) -> i32 {
    // SAFETY: see above.
    let (name, data) = unsafe { (owned(name, name_length), owned(data, data_length)) };
    answer(|state| {
        state.project.set(&text(name)?, data)?;
        Ok(Vec::new())
    })
}

/// # Safety
/// The buffer must come from `allocate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn remove_file(name: *mut u8, name_length: usize) -> i32 {
    // SAFETY: see above.
    let name = unsafe { owned(name, name_length) };
    answer(|state| {
        state.project.remove(&text(name)?);
        Ok(Vec::new())
    })
}

/// Answers with a [`crate::Report`] as JSON.
#[unsafe(no_mangle)]
pub extern "C" fn build_document() -> i32 {
    with_document(|document| json(&document.build()))
}

/// Answers with a PDF file for each page of a JSON list of ids: first the lengths as
/// little-endian numbers of 32 bits, then the files.
///
/// # Safety
/// The buffer must come from `allocate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn page_files(ids: *mut u8, ids_length: usize) -> i32 {
    // SAFETY: see above.
    let ids = unsafe { owned(ids, ids_length) };
    with_document(|document| {
        let ids: Vec<String> = serde_json::from_slice(&ids).map_err(|error| error.to_string())?;
        let files = document.page_files(&ids)?;
        let lengths = files.iter().map(|file| file.len() as u32);
        let mut answer: Vec<u8> = lengths.flat_map(u32::to_le_bytes).collect();
        answer.extend(files.into_iter().flatten());
        Ok(answer)
    })
}

/// Answers with a [`crate::document::SourceMap`] as JSON.
///
/// # Safety
/// The buffer must come from `allocate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn source_map(id: *mut u8, id_length: usize) -> i32 {
    // SAFETY: see above.
    let id = unsafe { owned(id, id_length) };
    with_document(|document| json(&document.source_map(&text(id)?)?))
}

/// Answers with the PDF file of the document.
#[unsafe(no_mangle)]
pub extern "C" fn document_file() -> i32 {
    with_document(Document::pdf)
}

/// Answers with the transcript.
#[unsafe(no_mangle)]
pub extern "C" fn transcript() -> i32 {
    with_document(|document| Ok(document.log().to_vec()))
}
