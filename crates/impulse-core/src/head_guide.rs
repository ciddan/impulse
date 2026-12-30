//! The steps of the guide that finds a head to suit the user: compare heads, get
//! the height right, save. Its looks are up to the app.

use crate::heads::{Fit, ROUNDS};
use crate::knockout::Knockout;

#[derive(Debug, Clone)]
pub enum Step {
    Welcome,
    Compare(Knockout),
    Height(Fit),
    /// Nothing left but to save it.
    Ready(Fit),
}

pub struct Guide {
    /// A head from before, to only change the height of.
    known: Option<Fit>,
    /// All steps so far. There is always one.
    steps: Vec<Step>,
}

impl Guide {
    pub fn new(known: Option<Fit>) -> Self {
        let steps = vec![Step::Welcome];
        Self { known, steps }
    }

    pub fn step(&self) -> &Step {
        self.steps.last().unwrap()
    }

    pub fn only_height(&self) -> bool {
        self.known.is_some()
    }

    /// `random` gives a number below the one it gets.
    pub fn start(&mut self, random: impl FnMut(usize) -> usize) {
        self.steps.push(match self.known {
            Some(fit) => Step::Height(fit),
            None => Step::Compare(Knockout::new(ROUNDS, random)),
        });
    }

    /// Choose one of three heads, or None if they all seem the same.
    pub fn choose(&mut self, option: Option<usize>) {
        if let Step::Compare(knockout) = self.step() {
            let mut knockout = knockout.clone();
            knockout.choose(option);
            self.steps.push(match knockout.winner() {
                Some(head) => Step::Height(Fit::new(head)),
                None => Step::Compare(knockout),
            });
        }
    }

    /// Try another height.
    pub fn set_height(&mut self, degrees: i32) {
        if let Some(Step::Height(fit)) = self.steps.last_mut() {
            *fit = fit.at_height(degrees);
        }
    }

    /// The height is right.
    pub fn accept_height(&mut self) {
        if let Step::Height(fit) = self.step() {
            let ready = Step::Ready(*fit);
            self.steps.push(ready);
        }
    }

    pub fn back(&mut self) {
        if self.steps.len() > 1 {
            self.steps.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(guide: &Guide) -> Option<usize> {
        match guide.step() {
            Step::Compare(knockout) => knockout.round(),
            _ => None,
        }
    }

    #[test]
    fn it_goes_from_the_rounds_to_the_height_and_back() {
        let mut g = Guide::new(None);
        g.back();
        assert!(matches!(g.step(), Step::Welcome));
        g.start(|_| 0);
        for n in 0..4 {
            assert_eq!(round(&g), Some(n));
            g.choose(None);
        }
        let Step::Height(fit) = *g.step() else {
            panic!("{:?}", g.step());
        };
        assert_eq!(fit, Fit::new(0));
        g.set_height(-20);
        g.accept_height();
        let wanted = fit.at_height(-20);
        assert!(matches!(g.step(), Step::Ready(f) if *f == wanted));
        g.back();
        assert!(matches!(g.step(), Step::Height(f) if *f == wanted));
        for n in (0..4).rev() {
            g.back();
            assert_eq!(round(&g), Some(n));
        }
        g.back();
        assert!(matches!(g.step(), Step::Welcome));
    }

    #[test]
    fn a_choice_can_be_changed() {
        let mut g = Guide::new(None);
        g.start(|_| 0);
        let options = |g: &Guide| match g.step() {
            Step::Compare(knockout) => knockout.options(),
            _ => None,
        };
        let first = options(&g);
        g.choose(Some(2));
        assert_ne!(options(&g), first);
        g.back();
        assert_eq!(options(&g), first);
    }

    #[test]
    fn a_known_head_only_gets_another_height() {
        let known = Fit::new(3).at_height(10);
        let mut g = Guide::new(Some(known));
        g.start(|_| unreachable!());
        assert!(matches!(g.step(), Step::Height(f) if *f == known));
        g.set_height(0);
        g.accept_height();
        assert!(matches!(g.step(), Step::Ready(f) if *f == Fit::new(3)));
    }
}
