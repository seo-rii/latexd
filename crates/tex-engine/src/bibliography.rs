//! Bibliographies between two runs of a session.
//!
//! After each run a session looks at the `.aux` files as the program BibTeX would. If
//! the citations, the style or the databases have changed, it makes the `.bbl` files
//! that belong to them, and the next run reads these. See [`tex_bibtex`].

use std::collections::BTreeMap;
use std::sync::Arc;

use tex_bibtex::{Need, Options, Output};

use crate::host::{FileKind, Host};

type Data = Arc<[u8]>;

/// A `.bbl` file with its new contents, or `None` if the one of the document counts
/// again.
pub(crate) type Change = (String, Option<Data>);

#[derive(Default)]
pub(crate) struct Bibliographies {
    /// By the name of the `.aux` file.
    made: BTreeMap<String, Output>,
}

fn kind_of_file(kind: tex_bibtex::FileKind) -> FileKind {
    match kind {
        tex_bibtex::FileKind::Aux => FileKind::Tex,
        tex_bibtex::FileKind::Bst => FileKind::Bst,
        tex_bibtex::FileKind::Bib => FileKind::Bib,
    }
}

fn reader(host: &mut dyn Host) -> impl FnMut(&str, tex_bibtex::FileKind) -> Option<Data> + '_ {
    |name, kind| host.read(name, kind_of_file(kind)).map(|file| file.data)
}

fn result_name(aux: &str) -> String {
    format!("{}.bbl", aux.strip_suffix(".aux").unwrap_or(aux))
}

impl Bibliographies {
    /// `asked` and `written` are the names of the files that the last run has looked for
    /// and written, `host` has these files and all others, and `is_own` tells if the
    /// document came with a file.
    pub fn update(
        &mut self,
        asked: &[&str],
        written: &[&str],
        host: &mut dyn Host,
        is_own: &mut dyn FnMut(&str, &mut dyn Host) -> bool,
    ) -> Vec<Change> {
        let names = tex_bibtex::aux_files(asked, written, &mut reader(host));
        let mut changes = Vec::new();
        self.made.retain(|name, _| {
            let stays = names.contains(name);
            if !stays {
                changes.push((result_name(name), None));
            }
            stays
        });
        for name in names {
            let result = result_name(&name);
            let last = self.made.get(&name);
            let is_incomplete = match tex_bibtex::need(&name, last, &mut reader(host)) {
                Need::Nothing => continue,
                Need::Run => false,
                Need::Missing(_) => true,
            };
            // Papers often come with the finished bibliography and without its sources.
            if is_incomplete && is_own(&result, host) {
                self.made.remove(&name);
                changes.push((result, None));
                continue;
            }
            let output = tex_bibtex::run(&name, &Options::default(), &mut reader(host));
            changes.push((result, Some(output.bbl.as_slice().into())));
            self.made.insert(name, output);
        }
        changes
    }

    pub fn messages(&self) -> impl Iterator<Item = &tex_bibtex::Message> {
        self.made.values().flat_map(|output| &output.messages)
    }

    /// The styles and databases that were asked for, and whether they were there.
    pub fn sources(&self) -> impl Iterator<Item = (&str, FileKind, bool)> {
        let reads = self.made.values().flat_map(|output| &output.reads);
        reads
            .filter(|record| record.kind != tex_bibtex::FileKind::Aux)
            .map(|record| {
                let kind = kind_of_file(record.kind);
                (record.name.as_str(), kind, record.data.is_some())
            })
    }
}
