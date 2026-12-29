//! The new tab page's clock, drawn with the butterflies' characters.
//!
//! Every digit is traced from semibold Inter, with characters big enough to be read as such. The
//! widths and spacing are those of the design's clock, which is three quarters as big.

use crate::text::{Face, TextStyle};

/// Characters the digits are made of.
pub const DIGIT_TEXT: TextStyle = TextStyle::new(Face::MonoSemiBold, 12.0);
/// Distance between rows of characters.
pub const ROW_HEIGHT: f32 = 12.8;
/// Height of the clock.
pub const HEIGHT: f32 = ROW_HEIGHT * ROWS as f32;

const ROWS: usize = 11;

/// One digit, or the colon.
#[derive(Debug)]
pub struct Digit {
    /// Space it takes up, including the gaps around it.
    pub width: f32,
    /// Where its characters start inside that space.
    pub left: f32,
    pub top: f32,
    pub rows: [&'static str; ROWS],
}

/// The digits that spell `time`, such as `21:08`. Anything but digits and colons is left out.
pub fn digits(time: &str) -> impl Iterator<Item = &'static Digit> {
    time.chars().filter_map(|letter| match letter {
        ':' => Some(&COLON),
        _ => DIGITS.get(letter.to_digit(10)? as usize),
    })
}

/// Width of `time` at full size.
#[must_use]
pub fn width(time: &str) -> f32 {
    digits(time).map(|digit| digit.width).sum()
}

const COLON: Digit = Digit {
    width: 45.6,
    left: 8.4,
    top: 0.0,
    rows: [
        "", "", "", "%@@#", "%@@%", " ..", "", "", " ::", "%@@%", "#@@#",
    ],
};

const DIGITS: [Digit; 10] = [
    Digit {
        width: 116.0,
        left: 4.0,
        top: 0.0,
        rows: [
            "   +%@@@@@%+",
            " :@@@@*+*@@@@-",
            ".@@@#     *@@@:",
            "#@@@       @@@#",
            "@@@*       *@@@",
            "@@@+       +@@@",
            "@@@*       *@@@",
            "#@@@       @@@#",
            ":@@@*     *@@@:",
            " -@@@@+++@@@@-",
            "  .+@@@@@@@+.",
        ],
    },
    Digit {
        width: 81.5,
        left: 0.4,
        top: 0.0,
        rows: [
            "   -*@@@%",
            ".*@@@@@@%",
            "=@@+.#@@%",
            "::   #@@%",
            "     #@@%",
            "     #@@%",
            "     #@@%",
            "     #@@%",
            "     #@@%",
            "     #@@%",
            "     #@@%",
        ],
    },
    Digit {
        width: 109.1,
        left: 1.8,
        top: 0.0,
        rows: [
            "  :*@@@@@@%=",
            " *@@@#++*@@@@.",
            ":@@@:     %@@#",
            ".---      #@@#",
            "         =@@@:",
            "       :%@@%.",
            "     .*@@@+",
            "    +@@@*",
            "  =@@@#.",
            ".@@@@@########",
            "-@@@@@@@@@@@@@.",
        ],
    },
    Digit {
        width: 116.0,
        left: 1.8,
        top: 0.0,
        rows: [
            "   =%@@@@@@#:",
            " :@@@@*++#@@@*",
            " %@@*     -@@@:",
            "          -@@@.",
            "     .===#@@%-",
            "     :@@@@@#-",
            "      ..:-#@@@-",
            "           #@@@",
            ":@@@+     .@@@@",
            " +@@@@*++#@@@@:",
            "  .*%@@@@@@#=",
        ],
    },
    Digit {
        width: 116.0,
        left: 0.8,
        top: 0.0,
        rows: [
            "        %@@@@.",
            "      .@@@@@@.",
            "     :@@@*@@@.",
            "    -@@@::@@@.",
            "   =@@@. :@@@.",
            "  +@@%.  :@@@.",
            " *@@%    :@@@.",
            "+@@@#####%@@@##=",
            "*@@@@@@@@@@@@@@*",
            "         :@@@.",
            "         :@@@.",
        ],
    },
    Digit {
        width: 111.9,
        left: 5.8,
        top: 0.0,
        rows: [
            " =@@@@@@@@@@@",
            " *@@%########",
            " %@@=",
            " @@@: .::.",
            ".@@@#@@@@@@*.",
            ":%%@#=--+%@@@:",
            "          %@@@",
            "          =@@@",
            "*@@@      %@@#",
            ".%@@@*++*@@@%.",
            "  -#@@@@@@#-",
        ],
    },
    Digit {
        width: 114.7,
        left: 0.8,
        top: 0.0,
        rows: [
            "   .+@@@@@@%=",
            "  =@@@%**#@@@%.",
            " =@@@-    .%@@#",
            " @@@=  .::.",
            "-@@@.*@@@@@@*.",
            "=@@@@@+--=%@@@-",
            "=@@@%      #@@@",
            ".@@@=      =@@@",
            " #@@%.     %@@%",
            "  #@@@#++*@@@%.",
            "   -#@@@@@@#=",
        ],
    },
    Digit {
        width: 102.2,
        left: 0.0,
        top: 0.0,
        rows: [
            ":@@@@@@@@@@@@@.",
            ".#########@@@@",
            "         :@@@=",
            "        :@@@+",
            "       .@@@*",
            "       @@@#",
            "      %@@%",
            "     #@@%",
            "    *@@@.",
            "   +@@@:",
            "  =@@@:",
        ],
    },
    Digit {
        width: 114.7,
        left: 3.2,
        top: 0.0,
        rows: [
            "  .*%@@@@@%*.",
            " =@@@#+=+#@@@=",
            " @@@*     +@@@",
            " %@@*     *@@@",
            " .#@@%+=+%@@#.",
            "  :*@@@@@@@*:",
            " %@@%=...=%@@%.",
            "*@@@       @@@*",
            "#@@@.     .@@@#",
            ".%@@@*===*@@@%.",
            "  -#@@@@@@@#-",
        ],
    },
    Digit {
        width: 114.7,
        left: 0.0,
        top: 0.0,
        rows: [
            "   =%@@@@@@*:",
            " :@@@@*++#@@@*",
            " @@@#     .@@@*",
            ":@@@:      *@@@",
            " @@@*      @@@@:",
            " -@@@%+--*@@@@@-",
            "  .*@@@@@@+:@@@.",
            "     ...   +@@@",
            " %@@%     =@@@-",
            " .@@@@#**@@@@-",
            "   =%@@@@@%+.",
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::TextEngine;

    #[test]
    fn the_time_has_the_proportions_of_figma() {
        // Node 173:11597.
        let figma = 338.0 / 101.92;
        assert!((width("21:08") / HEIGHT - figma).abs() < 0.01);
        assert!(width("").abs() < 0.01);
        assert_eq!(digits("9:41 pm").count(), 4);
    }

    #[test]
    fn digits_stay_in_their_own_space() {
        let mut engine = TextEngine::new();
        // The font's own width: 600 units per character.
        let cell = engine.width("@", DIGIT_TEXT);
        assert!((cell - 7.2).abs() < 0.01, "{cell}");
        for digit in digits("0123456789:") {
            assert!(digit.left >= 0.0);
            for row in digit.rows {
                let right = digit.left + engine.width(row, DIGIT_TEXT);
                // The bar of the 4 reaches slightly into the next digit, as in Figma.
                assert!(right <= digit.width + cell, "{row} ends at {right}");
            }
        }
    }
}
