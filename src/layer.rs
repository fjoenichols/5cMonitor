//! Where the Card is relative to other windows.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Layer {
    /// On the desktop, under every other window.
    #[default]
    Behind,
    /// Over everything, because the user asked to see it.
    InFront,
    Hidden,
}

impl Layer {
    /// The hotkey: fetch the Card from wherever it is, or put it back.
    pub fn toggle_front(self) -> Self {
        if self == Layer::InFront { Layer::Behind } else { Layer::InFront }
    }

    pub fn toggle_hidden(self) -> Self {
        if self == Layer::Hidden { Layer::Behind } else { Layer::Hidden }
    }
}

#[cfg(test)]
mod tests {
    use super::Layer::*;

    #[test]
    fn hotkey_fetches_the_card_and_puts_it_back() {
        assert_eq!(Behind.toggle_front(), InFront);
        assert_eq!(InFront.toggle_front(), Behind);
        assert_eq!(Hidden.toggle_front(), InFront);
    }

    #[test]
    fn showing_a_hidden_card_puts_it_on_the_desktop() {
        assert_eq!(Behind.toggle_hidden(), Hidden);
        assert_eq!(InFront.toggle_hidden(), Hidden);
        assert_eq!(Hidden.toggle_hidden(), Behind);
    }
}
