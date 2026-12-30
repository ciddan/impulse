//! The guide that finds a head to suit the user: listen to three at a time, pick
//! one, get its height right, and save it. `impulse_core::head_guide` has the steps.

use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;

use impulse_core::head_guide::{Guide as Steps, Step};
use impulse_core::heads::{Fit, HEADS, HEIGHTS, HEIGHT_STEP};
use impulse_core::knockout::ROUNDS;
use relm4::adw::prelude::*;
use relm4::{adw, gtk, Sender};

use impulse_linux::audition::Audition;

use super::app::Msg;
use super::slider::ignore_scrolling;

struct Guide {
    dialog: adw::Dialog,
    header: adw::WindowTitle,
    back: gtk::Button,
    title: gtk::Label,
    text: gtk::Label,
    picture: gtk::DrawingArea,
    /// Up is higher, in steps from ear level.
    height: gtk::Scale,
    height_box: gtk::Box,
    sounds: gtk::Box,
    options: Vec<gtk::ToggleButton>,
    same: gtk::Button,
    next: gtk::Button,
    input: Sender<Msg>,
    /// Whether Surround is on, for what to say at the end.
    surround: bool,
    steps: RefCell<Steps>,
    /// None until the user starts.
    audition: RefCell<Option<Audition>>,
    /// Set while the guide itself changes the buttons or the slider.
    quiet: Cell<bool>,
}

/// `known` is a head from before, to only adjust the height of.
pub fn open(
    parent: &impl IsA<gtk::Widget>,
    known: Option<Fit>,
    surround: bool,
    input: &Sender<Msg>,
) {
    let name = match known {
        Some(_) => "Adjust the Height",
        None => "Find Your Head",
    };
    let header = adw::WindowTitle::new(name, "");
    let back = gtk::Button::builder()
        .icon_name("go-previous-symbolic")
        .tooltip_text("Back")
        .build();
    let bar = adw::HeaderBar::builder().title_widget(&header).build();
    bar.pack_start(&back);

    let label = |class: &str| {
        gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes([class])
            .build()
    };
    let (title, text) = (label("title-2"), label("body"));
    let picture = gtk::DrawingArea::builder()
        .content_width(240)
        .content_height(240)
        .halign(gtk::Align::Center)
        .accessible_role(gtk::AccessibleRole::Img)
        .build();
    picture.update_property(&[gtk::accessible::Property::Label(
        "Your head from above, with a dot that goes around it",
    )]);
    let most = (HEIGHTS / 2) as f64;
    let height = gtk::Scale::with_range(gtk::Orientation::Vertical, -most, most, 1.0);
    height.set_inverted(true);
    height.set_vexpand(true);
    height.set_halign(gtk::Align::Center);
    height.set_round_digits(0);
    height.set_has_origin(false);
    for step in 0..HEIGHTS {
        height.add_mark(step as f64 - most, gtk::PositionType::Right, None);
    }
    height.update_property(&[gtk::accessible::Property::Label("Height of the sound")]);
    ignore_scrolling(&height);
    let height_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    height_box.append(&gtk::Label::new(Some("Higher")));
    height_box.append(&height);
    height_box.append(&gtk::Label::new(Some("Lower")));
    let middle = gtk::Box::builder()
        .spacing(18)
        .halign(gtk::Align::Center)
        .build();
    middle.append(&picture);
    middle.append(&height_box);

    let sounds = gtk::Box::builder().spacing(12).homogeneous(true).build();
    let options: Vec<_> = (1..=3)
        .map(|n| {
            let b = gtk::ToggleButton::builder()
                .label(format!("Sound {n}"))
                .height_request(48)
                .build();
            sounds.append(&b);
            b
        })
        .collect();
    let same = gtk::Button::builder()
        .label("I Can’t Tell Them Apart")
        .css_classes(["flat"])
        .build();
    let next = gtk::Button::builder()
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build();

    let page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .valign(gtk::Align::Center)
        .build();
    page.append(&title);
    page.append(&text);
    page.append(&middle);
    page.append(&sounds);
    page.append(&next);
    page.append(&same);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&bar);
    view.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&page)
            .build(),
    ));
    let dialog = adw::Dialog::builder()
        .title(name)
        .content_width(480)
        .content_height(620)
        .child(&view)
        .build();

    let guide = Rc::new(Guide {
        dialog,
        header,
        back,
        title,
        text,
        picture,
        height,
        height_box,
        sounds,
        options,
        same,
        next,
        input: input.clone(),
        surround,
        steps: RefCell::new(Steps::new(known)),
        audition: RefCell::default(),
        quiet: Cell::new(false),
    });
    guide.connect();
    guide.show();
    guide.dialog.set_default_widget(Some(&guide.next));
    guide.dialog.set_focus(Some(&guide.next));
    guide.dialog.present(Some(parent));
}

impl Guide {
    fn connect(self: &Rc<Self>) {
        // The dialog keeps the guide until it closes, everything else doesn't.
        let weak = Rc::downgrade(self);
        let on = move |f: fn(&Self)| {
            let weak = weak.clone();
            move || {
                if let Some(guide) = weak.upgrade() {
                    f(&guide);
                }
            }
        };
        let go = on(Self::go_on);
        self.next.connect_clicked(move |_| go());
        let go = on(Self::go_back);
        self.back.connect_clicked(move |_| go());
        let go = on(|g| g.choose(None));
        self.same.connect_clicked(move |_| go());
        for (i, b) in self.options.iter().enumerate() {
            let weak = Rc::downgrade(self);
            b.connect_toggled(move |_| {
                if let Some(guide) = weak.upgrade() {
                    guide.listen(i);
                }
            });
        }

        let weak = Rc::downgrade(self);
        self.height.connect_value_changed(move |s| {
            if let Some(guide) = weak.upgrade() {
                guide.set_height(s.value().round() as i32 * HEIGHT_STEP);
            }
        });

        let weak = Rc::downgrade(self);
        let drawn = Cell::new(None);
        self.picture.add_tick_callback(move |area, _| {
            let Some(guide) = weak.upgrade() else {
                return gtk::glib::ControlFlow::Break;
            };
            let angle = guide.angle();
            if drawn.replace(angle) != angle {
                area.queue_draw();
            }
            gtk::glib::ControlFlow::Continue
        });
        let weak = Rc::downgrade(self);
        self.picture.set_draw_func(move |area, cr, w, h| {
            if let Some(guide) = weak.upgrade() {
                let _ = draw(area, cr, w as f64, h as f64, guide.angle());
            }
        });

        let keep = RefCell::new(Some(self.clone()));
        self.dialog.connect_closed(move |_| {
            // Also ends the sound.
            keep.take();
        });
    }

    fn angle(&self) -> Option<f64> {
        self.audition.borrow().as_ref()?.angle()
    }

    fn picked(&self) -> Option<usize> {
        self.options.iter().position(|b| b.is_active())
    }

    fn play(&self, fit: Option<Fit>) {
        if let Some(audition) = &*self.audition.borrow() {
            audition.play(fit);
        }
    }

    /// Hear a sound, and pick it.
    fn listen(&self, i: usize) {
        if self.quiet.replace(true) {
            return;
        }
        for (n, b) in self.options.iter().enumerate() {
            b.set_active(n == i);
        }
        self.quiet.set(false);
        self.next.set_sensitive(true);
        if let Step::Compare(knockout) = self.steps.borrow().step() {
            self.play(knockout.options().map(|heads| Fit::new(heads[i])));
        }
    }

    /// Hear the head at another height, right away.
    fn set_height(&self, degrees: i32) {
        if self.quiet.get() {
            return;
        }
        self.steps.borrow_mut().set_height(degrees);
        if let Step::Height(fit) = self.steps.borrow().step() {
            self.play(Some(*fit));
        }
    }

    fn go_on(&self) {
        let step = self.steps.borrow().step().clone();
        match step {
            Step::Welcome => self.start(),
            Step::Compare(_) => self.choose(self.picked()),
            Step::Height(fit) if self.steps.borrow().only_height() => self.save(fit),
            Step::Height(_) => {
                self.steps.borrow_mut().accept_height();
                self.show();
            }
            Step::Ready(fit) => self.save(fit),
        }
    }

    fn start(&self) {
        let input = self.input.clone();
        let failed = move || input.emit(Msg::Say("The sound stopped. Try the guide again."));
        match Audition::start(failed) {
            Ok(a) => {
                if !self.steps.borrow().only_height() {
                    a.prepare((0..HEADS.len()).map(Fit::new));
                }
                *self.audition.borrow_mut() = Some(a);
                let random = |below| gtk::glib::random_int_range(0, below as i32) as usize;
                self.steps.borrow_mut().start(random);
                self.show();
            }
            Err(_) => {
                self.input
                    .emit(Msg::Say("Couldn’t play the sounds. Is pw-cat installed?"));
                self.dialog.close();
            }
        }
    }

    fn choose(&self, option: Option<usize>) {
        self.steps.borrow_mut().choose(option);
        self.show();
    }

    fn save(&self, fit: Fit) {
        self.input.emit(Msg::MyHead(fit.id()));
        self.dialog.close();
    }

    fn go_back(&self) {
        self.steps.borrow_mut().back();
        if let Step::Welcome = self.steps.borrow().step() {
            self.audition.take();
        }
        self.show();
    }

    /// Show the step the user is at. It is silent, except for the height: there the
    /// sound goes on, so the slider can be heard.
    fn show(&self) {
        let steps = self.steps.borrow();
        let step = steps.step();
        let round = match step {
            Step::Compare(knockout) => knockout.round(),
            _ => None,
        };
        let height = match step {
            Step::Height(fit) => Some(*fit),
            _ => None,
        };
        if let (Some(fit), Some(audition)) = (height, &*self.audition.borrow()) {
            audition.prepare(fit.all_heights());
        }
        self.play(height);
        self.quiet.set(true);
        for b in &self.options {
            b.set_active(false);
        }
        if let Some(fit) = height {
            self.height.set_value((fit.height() / HEIGHT_STEP) as f64);
        }
        self.quiet.set(false);

        let words = words(step, steps.only_height(), self.surround);
        self.header.set_subtitle(&words.subtitle);
        self.title.set_label(words.title);
        self.text.set_label(words.text);
        self.next.set_label(words.next);
        self.next.set_sensitive(round.is_none());
        self.back.set_visible(!matches!(step, Step::Welcome));
        self.picture
            .set_visible(round.is_some() || height.is_some());
        self.height_box.set_visible(height.is_some());
        self.sounds.set_visible(round.is_some());
        self.same.set_visible(round.is_some());
    }
}

struct Words {
    subtitle: String,
    title: &'static str,
    text: &'static str,
    next: &'static str,
}

fn words(step: &Step, only_height: bool, surround: bool) -> Words {
    let round = match step {
        Step::Compare(knockout) => knockout.round(),
        _ => None,
    };
    let (title, text, next) = match step {
        Step::Welcome if only_height => (
            "Too High or Too Low?",
            "You’ll hear a sound go around you, and move a slider until it is level with your \
             ears.\n\nPut your headphones on, pause anything else that plays, and turn your volume \
             down a little to begin with. The sound starts right away.",
            "Start",
        ),
        Step::Welcome => (
            "Find the Head That Suits You",
            "Everyone’s ears shape sound a little differently. You’ll hear a sound go around you \
             in three versions at a time, and pick the best one.\n\nPut your headphones on, pause \
             anything else that plays, and turn your volume down a little to begin with.",
            "Start",
        ),
        Step::Compare(_) if round == Some(ROUNDS - 1) => (
            "Which of These Is Best?",
            "These three won their rounds. Which one follows the dot best?",
            "Next",
        ),
        Step::Compare(_) => (
            "Which Sound Follows the Dot Best?",
            "It should go all the way around you, level with your ears. Listen to each one as \
             long as you like.",
            "Next",
        ),
        Step::Height(_) => (
            "Is It Level With Your Ears?",
            "If the sound seems to pass above you, move the slider down. If it passes below, move \
             it up.",
            if only_height { "Save" } else { "Next" },
        ),
        Step::Ready(_) => (
            "Your Head Is Ready",
            if surround {
                "Surround will use it from now on. You’ll find it as “My Head” in the list of heads."
            } else {
                "Surround will use it when you turn it on. You’ll find it as “My Head” in the list \
                 of heads."
            },
            "Save",
        ),
    };
    let subtitle = match round {
        Some(n) if n + 1 == ROUNDS => "The Final".into(),
        Some(n) => format!("Round {} of {}", n + 1, ROUNDS),
        None => String::new(),
    };
    Words {
        subtitle,
        title,
        text,
        next,
    }
}

/// A head from above, and where the sound is.
fn draw(
    area: &gtk::DrawingArea,
    cr: &gtk::cairo::Context,
    w: f64,
    h: f64,
    angle: Option<f64>,
) -> Result<(), gtk::cairo::Error> {
    let set = |c: gtk::gdk::RGBA, alpha: f64| {
        let [r, g, b] = [c.red(), c.green(), c.blue()].map(f64::from);
        cr.set_source_rgba(r, g, b, alpha);
    };
    let text = area.color();
    let around = w.min(h) / 2.0 - 12.0;
    let head = around * 0.36;
    cr.translate(w / 2.0, h / 2.0);

    set(text, 0.3);
    cr.set_line_width(1.0);
    cr.set_dash(&[3.0, 5.0], 0.0);
    cr.arc(0.0, 0.0, around, 0.0, TAU);
    cr.stroke()?;
    cr.set_dash(&[], 0.0);

    // One shape, so what overlaps isn't darker.
    cr.push_group();
    set(text, 1.0);
    for side in [-1.0, 1.0] {
        cr.save()?;
        cr.translate(side * head, 0.0);
        cr.scale(head * 0.18, head * 0.36);
        cr.arc(0.0, 0.0, 1.0, 0.0, TAU);
        cr.restore()?;
        cr.fill()?;
    }
    cr.move_to(-head * 0.24, -head * 0.95);
    cr.line_to(0.0, -head * 1.3);
    cr.line_to(head * 0.24, -head * 0.95);
    cr.fill()?;
    cr.arc(0.0, 0.0, head, 0.0, TAU);
    cr.fill()?;
    cr.pop_group_to_source()?;
    cr.paint_with_alpha(0.35)?;

    let dot = angle.unwrap_or(0.0).to_radians() - FRAC_PI_2;
    let accent = adw::StyleManager::default().accent_color_rgba();
    set(accent, if angle.is_some() { 1.0 } else { 0.4 });
    cr.arc(around * dot.cos(), around * dot.sin(), 9.0, 0.0, TAU);
    cr.fill()
}
