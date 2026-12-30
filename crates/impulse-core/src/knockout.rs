//! Finding the best of nine by listening to three at a time: three rounds, and a
//! final between their winners.

/// Numbers from 0 to 8, of which a lower one is the safer choice.
pub type Three = [usize; 3];

/// Rounds, with the final.
pub const ROUNDS: usize = 4;

#[derive(Debug, Clone)]
pub struct Knockout {
    rounds: [Three; ROUNDS - 1],
    /// The winner of every round so far.
    winners: Vec<usize>,
}

impl Knockout {
    /// `random` gives a number below the one it gets. The order is up to chance,
    /// so doing it again tells whether someone really hears a difference.
    pub fn new(mut rounds: [Three; ROUNDS - 1], mut random: impl FnMut(usize) -> usize) -> Self {
        shuffle(&mut rounds, &mut random);
        for three in &mut rounds {
            shuffle(three, &mut random);
        }
        Self {
            rounds,
            winners: Vec::new(),
        }
    }

    /// The round to decide, from 0, or None when the final is over.
    pub fn round(&self) -> Option<usize> {
        Some(self.winners.len()).filter(|n| *n < ROUNDS)
    }

    /// What to choose from.
    pub fn options(&self) -> Option<Three> {
        let round = self.round()?;
        let last = || [self.winners[0], self.winners[1], self.winners[2]];
        Some(self.rounds.get(round).copied().unwrap_or_else(last))
    }

    /// Choose one of the options, or None if they all seem the same: then the
    /// safest goes on, instead of a random one.
    pub fn choose(&mut self, option: Option<usize>) {
        let Some(three) = self.options() else {
            return;
        };
        let safest = three.into_iter().min();
        self.winners.extend(option.map(|i| three[i]).or(safest));
    }

    /// Decide the last round again.
    pub fn back(&mut self) {
        self.winners.pop();
    }

    pub fn winner(&self) -> Option<usize> {
        self.winners.get(ROUNDS - 1).copied()
    }
}

fn shuffle<T>(items: &mut [T], random: &mut impl FnMut(usize) -> usize) {
    for i in (1..items.len()).rev() {
        items.swap(i, random(i + 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUNDS_OF_NINE: [Three; 3] = [[0, 3, 5], [1, 6, 7], [2, 4, 8]];

    fn all_orders() -> impl Iterator<Item = Knockout> {
        (0..50).map(|seed| {
            let mut state = seed;
            Knockout::new(ROUNDS_OF_NINE, move |below| {
                state = (state * 1103515245 + 12345) % (1 << 31);
                (state >> 16) % below
            })
        })
    }

    #[test]
    fn whoever_is_always_preferred_wins() {
        for favorite in 0..9 {
            for mut k in all_orders() {
                while let Some(three) = k.options() {
                    k.choose(Some(three.iter().position(|n| *n == favorite).unwrap_or(1)));
                }
                assert_eq!(k.winner(), Some(favorite));
            }
        }
    }

    #[test]
    fn everyone_takes_part_once_in_any_order() {
        let mut firsts = Vec::new();
        for mut k in all_orders() {
            firsts.push(k.options().unwrap()[0]);
            let mut seen = Vec::new();
            for _ in 1..ROUNDS {
                seen.extend(k.options().unwrap());
                k.choose(Some(0));
            }
            seen.sort();
            assert_eq!(seen, Vec::from_iter(0..9));
        }
        firsts.sort();
        firsts.dedup();
        assert_eq!(firsts.len(), 9);
    }

    #[test]
    fn hearing_no_difference_gives_the_safest() {
        for mut k in all_orders() {
            while k.round().is_some() {
                k.choose(None);
            }
            assert_eq!(k.winner(), Some(0));
        }
    }

    #[test]
    fn a_choice_can_be_changed() {
        let mut k = all_orders().next().unwrap();
        k.back();
        let first = k.options();
        k.choose(Some(2));
        k.back();
        assert_eq!((k.round(), k.options()), (Some(0), first));
        for _ in 0..ROUNDS {
            k.choose(Some(0));
        }
        let winner = k.winner();
        k.choose(Some(1));
        assert_eq!((k.round(), k.winner()), (None, winner));
        k.back();
        assert_eq!((k.round(), k.winner()), (Some(ROUNDS - 1), None));
    }
}
