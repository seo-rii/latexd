//! Where a bibliography program would run.
//!
//! No BibTeX is part of this build yet. A document uses the `.bbl` file of its
//! project, if there is one, because the engine finds it by name. A library that
//! makes the file belongs into [`make`]: its result is given to the session and the
//! document is typeset again.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::files::Project;

/// Files that the document has written, by name.
pub type Outputs = BTreeMap<String, Arc<[u8]>>;

/// The contents of `JOB.bbl`, or `None` if there is nothing new.
pub fn make(_job: &str, _outputs: &Outputs, _project: &Project) -> Option<Vec<u8>> {
    None
}

/// What the user should know about a bibliography that nothing has made.
pub fn missing_message(job: &str, outputs: &Outputs, project: &Project) -> Option<String> {
    let bbl = format!("{job}.bbl");
    if project.contains(&bbl) {
        return None;
    }
    let asks = |data: &[u8]| {
        data.split(|&byte| byte == b'\n')
            .any(|line| line.starts_with(b"\\bibdata{"))
    };
    let biber = outputs.contains_key(&format!("{job}.bcf"));
    let bibtex = outputs
        .iter()
        .any(|(name, data)| name.ends_with(".aux") && asks(data));
    (biber || bibtex).then(|| {
        format!("the browser engine can not run BibTeX or Biber; add {bbl} to the project")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_bibliography_is_reported_once_it_is_asked_for() {
        let project = Project::default();
        let mut outputs = Outputs::new();
        outputs.insert("main.aux".into(), Arc::from(&b"\\relax\n"[..]));
        assert_eq!(missing_message("main", &outputs, &project), None);
        let aux = b"\\relax\n\\bibstyle{plain}\n\\bibdata{refs}\n";
        outputs.insert("main.aux".into(), Arc::from(&aux[..]));
        let message = missing_message("main", &outputs, &project).unwrap();
        assert!(message.contains("main.bbl"));
        project.set("main.bbl", Vec::new()).unwrap();
        assert_eq!(missing_message("main", &outputs, &project), None);
    }
}
