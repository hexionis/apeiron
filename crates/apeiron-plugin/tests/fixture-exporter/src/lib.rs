//! Writes `*.lines` archives: each file as a line `path=content`, in the
//! order given. A file named `refuse` makes it refuse.

wit_bindgen::generate!({ path: "../../wit", world: "exporter-plugin" });

use exports::apeiron::plugin::exporter::{File, Guest, Info};

struct Exporter;

impl Guest for Exporter {
    fn describe() -> Info {
        Info {
            name: "test-exporter".into(),
            version: "1.0".into(),
            description: "Writes path=content lines".into(),
            patterns: vec!["*.lines".into()],
            permissions: vec![],
        }
    }

    fn write(files: Vec<File>) -> Result<Vec<u8>, String> {
        let mut out = String::new();
        for file in files {
            if file.path.ends_with("refuse") {
                return Err("refused on purpose".into());
            }
            let content = String::from_utf8(file.content).map_err(|_| "not UTF-8".to_string())?;
            out.push_str(&format!("{}={content}\n", file.path));
        }
        Ok(out.into_bytes())
    }
}

export!(Exporter);
