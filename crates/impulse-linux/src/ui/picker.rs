//! A long list to search, and dialogs made of one.

use std::rc::Rc;

use relm4::adw::prelude::*;
use relm4::{adw, gtk};

/// How a line in a list looks.
pub struct Line {
    pub title: String,
    pub subtitle: String,
    pub icon: &'static str,
}

/// Every word has to be somewhere in the name.
pub fn matches(name: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    query
        .split_whitespace()
        .all(|word| name.contains(&word.to_lowercase()))
}

/// A search field, and below it what `find` gives for the text in it. `nothing`
/// says why when that is nothing.
pub fn search_list<T: Clone + 'static>(
    find: impl Fn(&str) -> Vec<T> + 'static,
    line: impl Fn(&T) -> Line + 'static,
    nothing: impl Fn(&str) -> String + 'static,
    chosen: impl Fn(T) + 'static,
) -> (gtk::SearchEntry, gtk::Box) {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text("Search by name")
        .hexpand(true)
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .valign(gtk::Align::Start)
        .css_classes(["boxed-list"])
        .build();
    let why = gtk::Label::builder()
        .css_classes(["dim-label"])
        .wrap(true)
        .justify(gtk::Justification::Center)
        .margin_top(12)
        .build();
    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .build();
    all.append(&entry);
    all.append(&why);
    all.append(&list);

    let chosen = Rc::new(chosen);
    let fill = move |query: &str| {
        list.remove_all();
        let found = find(query);
        why.set_visible(found.is_empty());
        list.set_visible(!found.is_empty());
        if found.is_empty() {
            why.set_label(&nothing(query));
        }
        for item in found {
            let line = line(&item);
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .activatable(true)
                .build();
            // Only once markup is off: these may have an &.
            row.set_title(&line.title);
            row.set_subtitle(&line.subtitle);
            row.add_suffix(&gtk::Image::from_icon_name(line.icon));
            let chosen = chosen.clone();
            row.connect_activated(move |_| chosen(item.clone()));
            list.append(&row);
        }
    };
    fill("");
    entry.connect_search_changed(move |e| fill(&e.text()));
    // Escape clears the search first. The field keeps it from the dialog.
    entry.connect_stop_search(|e| {
        if !e.text().is_empty() {
            e.set_text("");
        } else if let Some(d) = e.ancestor(adw::Dialog::static_type()) {
            d.downcast::<adw::Dialog>().unwrap().close();
        }
    });
    (entry, all)
}

/// A dialog that scrolls through `parts`.
pub fn dialog(title: &str, parts: &[&gtk::Widget]) -> adw::Dialog {
    let page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(6)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .build();
    for part in parts {
        page.append(*part);
    }
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&page)
            .build(),
    ));
    adw::Dialog::builder()
        .title(title)
        .content_width(520)
        .content_height(620)
        .child(&view)
        .build()
}

/// For closing a dialog from something inside it. The dialog only exists once
/// its contents do, hence the detour.
#[derive(Clone, Default)]
pub struct Closer(Rc<gtk::glib::WeakRef<adw::Dialog>>);

impl Closer {
    pub fn set(&self, dialog: &adw::Dialog) {
        self.0.set(Some(dialog));
    }

    pub fn close(&self) {
        if let Some(d) = self.0.upgrade() {
            d.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_any_words_in_any_order() {
        assert!(matches("Dan Clark Audio Ether CX", "cx ETHER"));
        assert!(!matches("Ether Flow", "cx ether"));
        assert!(matches("anything", "  "));
    }
}
