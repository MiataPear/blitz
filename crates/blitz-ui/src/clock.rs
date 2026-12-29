//! The new tab page clock, drawn in characters like the butterflies.
//!
//! Traced in Figma from Inter Medium ("Blitz / Clock digit", node 170:11205), so the digits keep the
//! shape and spacing of the interface font.

/// Rows in every character.
pub const ROWS: usize = 14;
/// Font size and row pitch of the art, in logical pixels.
pub const SIZE: f32 = 7.0;
pub const ROW_HEIGHT: f32 = SIZE * 1.04;
pub const HEIGHT: f32 = ROWS as f32 * ROW_HEIGHT;
/// How far art may reach past its advance. The bar of the 4 does, into the next character's margin.
pub const OVERHANG: f32 = 3.5;

/// One character of the clock.
#[derive(Debug)]
pub struct Glyph {
    /// Distance to the next character.
    pub advance: f32,
    /// Where the art starts inside that distance.
    pub offset: (f32, f32),
    pub rows: [&'static str; ROWS],
}

/// Art for one character of an `HH:MM` time.
#[must_use]
pub const fn glyph(character: char) -> Option<&'static Glyph> {
    match character {
        '0'..='9' => Some(&DIGITS[character as usize - '0' as usize]),
        ':' => Some(&COLON),
        _ => None,
    }
}

/// Width of a time in logical pixels.
#[must_use]
pub fn width(time: &str) -> f32 {
    time.chars()
        .filter_map(glyph)
        .map(|glyph| glyph.advance)
        .sum()
}

const DIGITS: [Glyph; 10] = [
    Glyph {
        advance: 84.0,
        offset: (4.2, 0.0),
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
    Glyph {
        advance: 59.0,
        offset: (6.72, 0.0),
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
    Glyph {
        advance: 79.0,
        offset: (9.66, 0.0),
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
    Glyph {
        advance: 84.0,
        offset: (9.66, 0.0),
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
    Glyph {
        advance: 84.0,
        offset: (7.56, 0.0),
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
    Glyph {
        advance: 81.0,
        offset: (7.14, 0.0),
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
    Glyph {
        advance: 83.0,
        offset: (4.62, 0.0),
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
    Glyph {
        advance: 74.0,
        offset: (6.3, 0.0),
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
    Glyph {
        advance: 83.0,
        offset: (3.7, 0.0),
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
    Glyph {
        advance: 83.0,
        offset: (5.04, 0.0),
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

const COLON: Glyph = Glyph {
    advance: 33.0,
    offset: (8.1, 2.8),
    rows: [
        "", "", ".%%.", "%@@%", ".%%.", "", "", "", "", ".%%.", "%@@%", ".%%.", "", "",
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character_of_a_time_has_art() {
        for character in "0123456789:".chars() {
            let glyph = glyph(character).expect("art");
            assert!(glyph.rows.iter().any(|row| !row.is_empty()));
            assert!(
                glyph.offset.0 > OVERHANG,
                "{character} may touch the one before"
            );
            for row in glyph.rows {
                // IBM Plex Mono advances 0.6 em.
                let right = glyph.offset.0 + row.len() as f32 * SIZE * 0.6;
                assert!(
                    right <= glyph.advance + OVERHANG,
                    "{character} is {right} wide"
                );
            }
        }
        assert!(glyph('x').is_none());
    }

    #[test]
    fn width_matches_the_figma_frame() {
        assert!((width("21:08") - 338.0).abs() < f32::EPSILON);
    }
}
