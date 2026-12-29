//! The new tab page's clock, drawn with the butterflies' characters.
//!
//! Every digit is traced from Inter Medium at 84 px and keeps Inter's widths and spacing, so the
//! time takes up the room it would as plain text.

use crate::text::{Face, TextStyle};

/// Characters the digits are made of.
pub const DIGIT_TEXT: TextStyle = TextStyle::new(Face::MonoSemiBold, 7.0);
/// Distance between rows of characters.
pub const ROW_HEIGHT: f32 = 7.28;
/// Height of the clock.
pub const HEIGHT: f32 = ROW_HEIGHT * ROWS as f32;

const ROWS: usize = 14;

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
    width: 33.0,
    left: 8.1,
    top: 2.8,
    rows: [
        "", "", ".%%.", "%@@%", ".%%.", "", "", "", "", ".%%.", "%@@%", ".%%.", "", "",
    ],
};

const DIGITS: [Digit; 10] = [
    Digit {
        width: 84.0,
        left: 4.2,
        top: 0.0,
        rows: [
            "    =%@@@@@@%=",
            "  -@@@@#**#@@@@-",
            " -@@@#.    .#@@@-",
            ".@@@#        #@@@.",
            "+@@@:        :@@@+",
            "#@@%          %@@#",
            "%@@#          #@@%",
            "%@@#          #@@%",
            "#@@%          %@@#",
            "+@@@.        .@@@+",
            ".@@@#        #@@@.",
            " =@@@*.    .*@@@=",
            "  -@@@@#**#@@@@-",
            "   .+%@@@@@@%+.",
        ],
    },
    Digit {
        width: 59.0,
        left: 6.72,
        top: 0.0,
        rows: [
            "    :*@@@@",
            " .+@@@@@@@",
            "+@@@#-#@@@",
            "*%=.  #@@@",
            ".     #@@@",
            "      #@@@",
            "      #@@@",
            "      #@@@",
            "      #@@@",
            "      #@@@",
            "      #@@@",
            "      #@@@",
            "      #@@@",
            "      #@@@",
        ],
    },
    Digit {
        width: 79.0,
        left: 9.66,
        top: 0.0,
        rows: [
            "  .+%@@@@@@#=",
            " +@@@%***#@@@@-",
            "+@@@-      *@@@:",
            "@@@*        @@@+",
            " ..         @@@=",
            "           #@@%",
            "         :%@@%.",
            "        +@@@+",
            "      -@@@%:",
            "    :#@@@=",
            "   *@@@*",
            " =@@@%:",
            "#@@@@%##########",
            "@@@@@@@@@@@@@@@@",
        ],
    },
    Digit {
        width: 84.0,
        left: 9.66,
        top: 0.0,
        rows: [
            "   -*@@@@@@@*-",
            " :%@@@#***%@@@%.",
            ":@@@*.     .%@@%",
            "-**+        =@@@.",
            "            *@@@",
            "         .-#@@%:",
            "      @@@@@@#-",
            "      *###@@@@*:",
            "           .*@@@-",
            "             #@@@",
            "+**=         #@@@",
            "*@@@+       +@@@*",
            " *@@@@#***%@@@@+",
            "  .+#@@@@@@@#=.",
        ],
    },
    Digit {
        width: 84.0,
        left: 7.56,
        top: 0.0,
        rows: [
            "         .%@@@@",
            "        :@@@@@@",
            "       :@@@#@@@",
            "      -@@@-=@@@",
            "     =@@@: =@@@",
            "    +@@@.  =@@@",
            "   *@@%.   =@@@",
            "  *@@%     =@@@",
            " #@@#      =@@@",
            "%@@@+++++++#@@@+++.",
            "@@@@@@@@@@@@@@@@@@:",
            ":----------*@@@---",
            "           =@@@",
            "           =@@@",
        ],
    },
    Digit {
        width: 81.0,
        left: 7.14,
        top: 0.0,
        rows: [
            "  *@@@@@@@@@@@@%",
            "  %@@@#########*",
            "  @@@-",
            " .@@@.",
            " -@@@   .:.",
            " +@@%+%@@@@@%=",
            " #@@@@#*+*#@@@@-",
            "  .::      .#@@@-",
            "             %@@%",
            "             +@@@",
            ".***:        %@@%",
            " %@@%:     .#@@@:",
            " .#@@@%***#@@@%:",
            "   -*@@@@@@@#-",
        ],
    },
    Digit {
        width: 83.0,
        left: 4.62,
        top: 0.0,
        rows: [
            "     =#@@@@@@#=",
            "   -@@@@####@@@@-",
            "  -@@@+      *@@@-",
            " .@@@=        +**=",
            " *@@#    .:.",
            " @@@= =#@@@@@%+.",
            " @@@*@@%*++#@@@@=",
            ".@@@@%:      *@@@=",
            " @@@@.        #@@@",
            " %@@%         =@@@.",
            " =@@@.        #@@@",
            "  #@@%-     .*@@@-",
            "   *@@@%***#@@@@-",
            "    .+%@@@@@@#=",
        ],
    },
    Digit {
        width: 74.0,
        left: 6.3,
        top: 0.0,
        rows: [
            "@@@@@@@@@@@@@@@@",
            "############@@@@",
            "           :@@@=",
            "          .@@@*",
            "         .@@@#",
            "         %@@%",
            "        #@@%.",
            "       *@@@.",
            "      +@@@:",
            "     =@@@-",
            "    :@@@+",
            "   :@@@*",
            "  .@@@#",
            "  %@@%",
        ],
    },
    Digit {
        width: 83.0,
        left: 3.7,
        top: 0.0,
        rows: [
            "   :+%@@@@@@%+:",
            " .+@@@%#**#%@@@+.",
            " =@@@+.    .+@@@=",
            ".*@@#:      :#@@*.",
            " +@@%-      -%@@+",
            " .+@@%=:..:=%@@+.",
            "   :*@@@@@@@@*:",
            " .+%@@@#**#@@@%+.",
            ":*@@%=.    .=%@@*:",
            "+@@%=        =%@@+",
            "+@@%-        -%@@+",
            "=%@@#:      :#@@%=",
            " -%@@@%*++*%@@@%-",
            "  .-*@@@@@@@@*-.",
        ],
    },
    Digit {
        width: 83.0,
        left: 5.04,
        top: 0.0,
        rows: [
            "    =#@@@@@@%+.",
            "  =@@@@#***@@@@+",
            " =@@@*      -@@@*",
            " @@@*        :@@@-",
            ":@@@-         @@@#",
            " @@@*        :@@@@",
            " +@@@+      -@@@@@",
            "  +@@@@#***@@%*@@@",
            "   .+%@@@@@#- +@@%",
            "       ..     %@@+",
            " *##+        =@@@",
            " =@@@+      +@@@-",
            "  =@@@@###%@@@%:",
            "   .+%@@@@@@#-",
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::TextEngine;

    #[test]
    fn the_time_is_as_wide_as_in_figma() {
        // Node 173:11597.
        assert!((width("21:08") - 338.0).abs() < 0.01);
        assert!((HEIGHT - 101.92).abs() < 0.01);
        assert!(width("").abs() < 0.01);
        assert_eq!(digits("9:41 pm").count(), 4);
    }

    #[test]
    fn digits_stay_in_their_own_space() {
        let mut engine = TextEngine::new();
        // The font's own width: 600 units per character.
        let cell = engine.width("@", DIGIT_TEXT);
        assert!((cell - 4.2).abs() < 0.01, "{cell}");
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
