//! The dialog for adding headphones: search AutoEq, or pick a file.

use std::rc::Rc;

use impulse_core::autoeq::HeadphoneEntry;
use relm4::adw::prelude::*;
use relm4::{adw, gtk};

use impulse_linux::pipewire::Output;

pub enum Choice {
    AutoEq(HeadphoneEntry, Output),
    File(Output),
}

const SHOWN: usize = 80;

/// Every word has to be somewhere in the name.
fn search<'a>(index: &'a [HeadphoneEntry], query: &str) -> Vec<&'a HeadphoneEntry> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    index
        .iter()
        .filter(|e| {
            let name = e.name.to_lowercase();
            e.has_ir && words.iter().all(|w| name.contains(w))
        })
        .take(SHOWN)
        .collect()
}

pub fn open(
    parent: &impl IsA<gtk::Widget>,
    index: Vec<HeadphoneEntry>,
    outputs: Vec<Output>,
    current: Option<&str>,
    chosen: impl Fn(Choice) + 'static,
) {
    let index = Rc::new(index);
    let outputs = Rc::new(outputs);
    let chosen = Rc::new(chosen);

    let dialog = adw::Dialog::builder()
        .title("Add Headphones")
        .content_width(520)
        .content_height(620)
        .build();
    let entry = gtk::SearchEntry::builder()
        .placeholder_text("Search by name")
        .hexpand(true)
        .build();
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

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .valign(gtk::Align::Start)
        .css_classes(["boxed-list"])
        .build();
    let nothing = gtk::Label::builder()
        .css_classes(["dim-label"])
        .wrap(true)
        .justify(gtk::Justification::Center)
        .margin_top(12)
        .build();
    let page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(6)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .build();
    page.append(&setup);
    page.append(&entry);
    page.append(&nothing);
    page.append(&list);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&page)
            .build(),
    ));
    dialog.set_child(Some(&view));

    let selected = {
        let (outputs, output) = (outputs.clone(), output.clone());
        move || outputs.get(output.selected() as usize).cloned()
    };

    let fill = {
        let (dialog, list, nothing) = (dialog.downgrade(), list.clone(), nothing.clone());
        let (index, chosen, selected) = (index.clone(), chosen.clone(), selected.clone());
        move |query: &str| {
            list.remove_all();
            let found = search(&index, query);
            nothing.set_visible(found.is_empty());
            nothing.set_label(&if query.trim().is_empty() {
                format!("{} measurements from AutoEq", index.len())
            } else {
                "Nothing by that name. Try fewer words.".into()
            });
            list.set_visible(!found.is_empty());
            for e in found {
                let row = adw::ActionRow::builder()
                    .use_markup(false)
                    .activatable(true)
                    .build();
                // Only once markup is off: these may have an &.
                row.set_title(&e.name);
                row.set_subtitle(&format!("{}, {}", e.source, e.form));
                row.add_suffix(&gtk::Image::from_icon_name("list-add-symbolic"));
                let (dialog, chosen, selected) = (dialog.clone(), chosen.clone(), selected.clone());
                let e = e.clone();
                row.connect_activated(move |_| {
                    if let Some(o) = selected() {
                        chosen(Choice::AutoEq(e.clone(), o));
                    }
                    if let Some(d) = dialog.upgrade() {
                        d.close();
                    }
                });
                list.append(&row);
            }
        }
    };
    fill("");
    entry.connect_search_changed(move |e| fill(&e.text()));
    let weak = dialog.downgrade();
    file.connect_activated(move |_| {
        if let Some(o) = selected() {
            chosen(Choice::File(o));
        }
        if let Some(d) = weak.upgrade() {
            d.close();
        }
    });
    dialog.set_focus(Some(&entry));
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_names_by_any_words_in_any_order() {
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
        let names = |q| {
            search(&index, q)
                .iter()
                .map(|e| e.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names("cx ETHER"), ["Dan Clark Audio Ether CX"]);
        assert_eq!(names("ether").len(), 2);
        assert!(names("  ").is_empty() && names("hd 600").is_empty());
    }
}
