//! The dialog for adding headphones: search AutoEq, or pick a file.

use std::rc::Rc;

use impulse_core::autoeq::HeadphoneEntry;
use relm4::adw::prelude::*;
use relm4::{adw, gtk};

use impulse_linux::pipewire::Output;

use super::picker::{self, matches, Closer, Line};

pub enum Choice {
    AutoEq(HeadphoneEntry, Output),
    File(Output),
}

const SHOWN: usize = 80;

/// Nothing until something is typed: there are thousands.
fn search(index: &[HeadphoneEntry], query: &str) -> Vec<HeadphoneEntry> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    index
        .iter()
        .filter(|e| e.has_ir && matches(&e.name, query))
        .take(SHOWN)
        .cloned()
        .collect()
}

pub fn open(
    parent: &impl IsA<gtk::Widget>,
    index: Vec<HeadphoneEntry>,
    outputs: Vec<Output>,
    current: Option<&str>,
    chosen: impl Fn(Choice) + 'static,
) {
    let chosen = Rc::new(chosen);
    let names: Vec<&str> = outputs.iter().map(|o| o.description.as_str()).collect();
    let output = adw::ComboRow::builder()
        .title("Plugged into")
        .use_subtitle(true)
        .model(&gtk::StringList::new(&names))
        .build();
    if let Some(i) = outputs
        .iter()
        .position(|o| Some(o.name.as_str()) == current)
    {
        output.set_selected(i as u32);
    }
    let file = adw::ButtonRow::builder()
        .title("Use a File of Your Own…")
        .build();
    let setup = adw::PreferencesGroup::new();
    setup.add(&output);
    setup.add(&file);

    let closer = Closer::default();
    let choose = {
        let closer = closer.clone();
        move |choice: &dyn Fn(Output) -> Choice| {
            if let Some(o) = outputs.get(output.selected() as usize) {
                chosen(choice(o.clone()));
            }
            closer.close();
        }
    };
    let pick = choose.clone();
    file.connect_activated(move |_| pick(&Choice::File));
    let count = index.len();
    let (entry, list) = picker::search_list(
        move |query| search(&index, query),
        |e| Line {
            title: e.name.clone(),
            subtitle: format!("{}, {}", e.source, e.form),
            icon: "list-add-symbolic",
        },
        move |query| {
            if query.trim().is_empty() {
                format!("{count} measurements from AutoEq")
            } else {
                "Nothing by that name. Try fewer words.".into()
            }
        },
        move |e| choose(&|o| Choice::AutoEq(e.clone(), o)),
    );
    let dialog = picker::dialog("Add Headphones", &[setup.upcast_ref(), list.upcast_ref()]);
    closer.set(&dialog);
    dialog.set_focus(Some(&entry));
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_headphones_with_files() {
        let entry = |name: &str, has_ir| HeadphoneEntry {
            source: "s".into(),
            form: "f".into(),
            name: name.into(),
            rank: 0,
            has_ir,
        };
        let index = [
            entry("Dan Clark Audio Ether CX", true),
            entry("Ether Flow", true),
            entry("Ether CX without files", false),
        ];
        let found = search(&index, "cx ether");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Dan Clark Audio Ether CX");
        assert!(search(&index, "  ").is_empty() && search(&index, "hd 600").is_empty());
    }
}
