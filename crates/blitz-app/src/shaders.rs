//! Has the graphics driver build `FemtoVG`'s shader programs all at once, and only the usual ones.
//!
//! `FemtoVG` builds 27 programs before it draws anything, one after the other, which takes about
//! 0.4 s. Blitz draws with six of them, and drivers build several at a time if nobody asks after
//! each one whether it is done. So this module stands in for the OpenGL functions that build and
//! use programs: it notes down what `FemtoVG` wants built and says that it is done. [`start`] then
//! hands the usual programs to the driver, and any other is built when it is first used.
//!
//! This depends on how `FemtoVG` 0.29 and glow 0.18 call OpenGL. Check it when either changes.
#![allow(unsafe_code)] // Everything here is called by, or calls, OpenGL code.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};

type Address = *const c_void;

const COMPILE_STATUS: u32 = 0x8B81;
const LINK_STATUS: u32 = 0x8B82;

/// All that `FemtoVG` sets in a program. Until a program is built, nobody knows where these are,
/// so `FemtoVG` is given their places in this list.
const UNIFORMS: [&CStr; 5] = [c"viewSize", c"tex", c"glyphtex", c"cliptex", c"frag"];

/// The programs Blitz draws with: the kind, and whether it draws glyphs.
const USUAL: [(u8, bool); 6] = [
    (0, false), // Shadows.
    (1, false), // Images.
    (2, false), // The first pass of shapes that are not convex.
    (5, false), // Plain colors.
    (5, true),  // Text.
    (6, false), // Copies.
];

thread_local! {
    static PROGRAMS: RefCell<Option<Programs>> = const { RefCell::new(None) };
}

/// Declares the real functions and what stands in for them, one method of [`Programs`] for each.
macro_rules! stand_in {
    ($($symbol:literal => $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)+) => {
        struct Real {
            $($name: extern "system" fn($($ty),*) $(-> $ret)?,)+
        }

        impl Real {
            /// `None` if the driver lacks one of the functions.
            fn load(find: &mut impl FnMut(&CStr) -> Address) -> Option<Self> {
                Some(Self {
                    $($name: {
                        let address = find($symbol);
                        if address.is_null() {
                            return None;
                        }
                        // SAFETY: whoever calls `stand_in` promises that this is the function of
                        // that name, and OpenGL gives it this type.
                        unsafe {
                            std::mem::transmute::<Address, extern "system" fn($($ty),*) $(-> $ret)?>(
                                address,
                            )
                        }
                    },)+
                })
            }

            fn stand_in(symbol: &CStr) -> Option<Address> {
                $(if symbol == $symbol {
                    return Some($name as Address);
                })+
                None
            }
        }

        $(extern "system" fn $name($($arg: $ty),*) $(-> $ret)? {
            PROGRAMS.with_borrow_mut(|programs| match programs {
                Some(programs) => programs.$name($($arg),*),
                None => Default::default(),
            })
        })+
    };
}

stand_in! {
    c"glShaderSource" => shader_source(
        shader: u32, count: i32, texts: *const *const c_char, lengths: *const i32
    );
    c"glCompileShader" => compile_shader(shader: u32);
    c"glGetShaderiv" => get_shader(shader: u32, what: u32, answer: *mut i32);
    c"glDetachShader" => detach_shader(program: u32, shader: u32);
    c"glDeleteShader" => delete_shader(shader: u32);
    c"glLinkProgram" => link_program(program: u32);
    c"glGetProgramiv" => get_program(program: u32, what: u32, answer: *mut i32);
    c"glGetUniformLocation" => uniform_location(program: u32, name: *const c_char) -> i32;
    c"glUseProgram" => use_program(program: u32);
    c"glUniform1i" => uniform_1i(place: i32, value: i32);
    c"glUniform2fv" => uniform_2fv(place: i32, count: i32, values: *const f32);
    c"glUniform4fv" => uniform_4fv(place: i32, count: i32, values: *const f32);
    c"glDeleteProgram" => delete_program(program: u32);
}

/// Finds OpenGL functions for `FemtoVG`, some of them the ones in this module. If the driver lacks
/// any of those, `FemtoVG` gets the real functions only.
///
/// # Safety
/// `find` must return the address of the OpenGL function with the given name, or null. One canvas
/// per thread may use this at a time, on that thread and with its context current.
pub unsafe fn stand_in(mut find: impl FnMut(&CStr) -> Address) -> impl FnMut(&CStr) -> Address {
    let real = Real::load(&mut find);
    let complete = real.is_some();
    PROGRAMS.set(real.map(Programs::new));
    move |symbol| {
        Real::stand_in(symbol)
            .filter(|_| complete)
            .unwrap_or_else(|| find(symbol))
    }
}

/// Have the driver build the usual programs. Most drivers do that while Blitz goes on.
///
/// # Safety
/// The canvas that uses [`stand_in`] must be alive and its context current.
pub unsafe fn start() {
    PROGRAMS.with_borrow_mut(|programs| {
        if let Some(programs) = programs {
            programs.start();
        }
    });
}

/// Fails if a program that was needed could not be built. What was drawn is then of no use.
pub fn check() -> Result<(), &'static str> {
    PROGRAMS.with_borrow(|programs| match programs {
        Some(programs) if programs.broken => Err("the driver can’t build Blitz’s shaders"),
        _ => Ok(()),
    })
}

struct Programs {
    real: Real,
    /// The shaders handed over last belong to one of the usual programs.
    usual: bool,
    known: HashMap<u32, Program>,
    in_use: u32,
    broken: bool,
}

enum Program {
    Noted {
        shaders: Vec<u32>,
        usual: bool,
    },
    Started {
        shaders: Vec<u32>,
    },
    /// Where the [`UNIFORMS`] really are.
    Built([i32; UNIFORMS.len()]),
}

impl Programs {
    fn new(real: Real) -> Self {
        Self {
            real,
            usual: false,
            known: HashMap::new(),
            in_use: 0,
            broken: false,
        }
    }

    // --- Building ------------------------------------------------------------------------------

    fn shader_source(
        &mut self,
        shader: u32,
        count: i32,
        texts: *const *const c_char,
        lengths: *const i32,
    ) {
        (self.real.shader_source)(shader, count, texts, lengths);
        // The fragment shader comes last and says which program this is.
        self.usual = count == 1 && !lengths.is_null() && {
            // SAFETY: glow hands over one text and its length.
            is_usual(unsafe {
                let length = usize::try_from(*lengths).unwrap_or(0);
                std::slice::from_raw_parts((*texts).cast(), length)
            })
        };
    }

    #[allow(clippy::unused_self)] // Happens in `start` or `use_program`.
    const fn compile_shader(&self, _: u32) {}

    fn get_shader(&self, shader: u32, what: u32, answer: *mut i32) {
        if what == COMPILE_STATUS {
            // SAFETY: there is room for one answer.
            unsafe { answer.write(1) };
        } else {
            (self.real.get_shader)(shader, what, answer);
        }
    }

    fn link_program(&mut self, program: u32) {
        let noted = Program::Noted {
            shaders: Vec::with_capacity(2),
            usual: self.usual,
        };
        self.known.insert(program, noted);
    }

    fn get_program(&self, program: u32, what: u32, answer: *mut i32) {
        if what == LINK_STATUS {
            // SAFETY: there is room for one answer.
            unsafe { answer.write(1) };
        } else {
            (self.real.get_program)(program, what, answer);
        }
    }

    /// `FemtoVG` is done with a program's shaders once it is linked. Here they are still needed.
    fn detach_shader(&mut self, program: u32, shader: u32) {
        if let Some(Program::Noted { shaders, .. }) = self.known.get_mut(&program) {
            shaders.push(shader);
        } else {
            (self.real.detach_shader)(program, shader);
        }
    }

    fn delete_shader(&self, shader: u32) {
        let needed = self.known.values().any(
            |program| matches!(program, Program::Noted { shaders, .. } if shaders.contains(&shader)),
        );
        if !needed {
            (self.real.delete_shader)(shader);
        }
    }

    fn start(&mut self) {
        let usual = self
            .known
            .iter_mut()
            .filter_map(|(id, program)| match program {
                Program::Noted {
                    shaders,
                    usual: true,
                } => Some((*id, std::mem::take(shaders))),
                _ => None,
            });
        let usual: Vec<_> = usual.collect();
        for (_, shaders) in &usual {
            self.compile(shaders);
        }
        for (id, shaders) in usual {
            (self.real.link_program)(id);
            self.known.insert(id, Program::Started { shaders });
        }
    }

    fn compile(&self, shaders: &[u32]) {
        for shader in shaders {
            (self.real.compile_shader)(*shader);
        }
    }

    /// Wait until the driver has built a program, if nobody did yet.
    fn finish(&mut self, program: u32) {
        let shaders = match self.known.get_mut(&program) {
            Some(Program::Noted { shaders, .. }) => {
                let shaders = std::mem::take(shaders);
                self.compile(&shaders);
                (self.real.link_program)(program);
                shaders
            }
            Some(Program::Started { shaders }) => std::mem::take(shaders),
            _ => return,
        };
        let mut done = 0;
        (self.real.get_program)(program, LINK_STATUS, &raw mut done);
        self.broken |= done == 0;
        let places = UNIFORMS.map(|name| {
            if done == 0 {
                -1
            } else {
                (self.real.uniform_location)(program, name.as_ptr())
            }
        });
        self.known.insert(program, Program::Built(places));
        self.let_go(program, shaders);
    }

    fn let_go(&self, program: u32, shaders: Vec<u32>) {
        for shader in shaders {
            (self.real.detach_shader)(program, shader);
            (self.real.delete_shader)(shader);
        }
    }

    fn delete_program(&mut self, program: u32) {
        if let Some(Program::Noted { shaders, .. } | Program::Started { shaders }) =
            self.known.remove(&program)
        {
            self.let_go(program, shaders);
        }
        (self.real.delete_program)(program);
    }

    // --- Drawing -------------------------------------------------------------------------------

    fn use_program(&mut self, program: u32) {
        self.finish(program);
        self.in_use = program;
        (self.real.use_program)(program);
    }

    #[allow(clippy::unused_self)]
    fn uniform_location(&self, _: u32, name: *const c_char) -> i32 {
        // SAFETY: glow hands over a C string.
        let name = unsafe { CStr::from_ptr(name) };
        let place = UNIFORMS.iter().position(|uniform| *uniform == name);
        place
            .and_then(|place| i32::try_from(place).ok())
            .unwrap_or(-1)
    }

    /// Where a uniform of the program in use really is.
    fn place(&self, place: i32) -> Option<i32> {
        let Some(Program::Built(places)) = self.known.get(&self.in_use) else {
            return None;
        };
        let place = *places.get(usize::try_from(place).ok()?)?;
        (place >= 0).then_some(place)
    }

    fn uniform_1i(&self, place: i32, value: i32) {
        if let Some(place) = self.place(place) {
            (self.real.uniform_1i)(place, value);
        }
    }

    fn uniform_2fv(&self, place: i32, count: i32, values: *const f32) {
        if let Some(place) = self.place(place) {
            (self.real.uniform_2fv)(place, count, values);
        }
    }

    fn uniform_4fv(&self, place: i32, count: i32, values: *const f32) {
        if let Some(place) = self.place(place) {
            (self.real.uniform_4fv)(place, count, values);
        }
    }
}

/// Whether a fragment shader belongs to one of the usual programs. `FemtoVG` starts every one with
/// its kind, a line that is only filled in for glyphs, and two for clips, which Blitz never uses.
fn is_usual(source: &[u8]) -> bool {
    let mut lines = source.split(|byte| *byte == b'\n');
    let kind = lines.find_map(|line| line.strip_prefix(b"#define SELECT_SHADER "));
    let kind = kind.and_then(|kind| std::str::from_utf8(kind).ok()?.parse().ok());
    let glyphs = lines.next() == Some(b"#define ENABLE_GLYPH_TEXTURE");
    let clips = lines.take(2).any(|line| !line.is_empty());
    kind.is_some_and(|kind| USUAL.contains(&(kind, glyphs))) && !clips
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What an imagined driver was asked to do.
    #[derive(Default)]
    struct Driver {
        names: u32,
        compiled: Vec<u32>,
        linked: Vec<u32>,
        detached: Vec<(u32, u32)>,
        deleted: Vec<u32>,
        /// How often it was asked whether something is done.
        asked: u32,
        /// The program that can't be built.
        broken: u32,
        in_use: u32,
        uniforms: Vec<(u32, i32, f32)>,
    }

    thread_local! {
        static DRIVER: RefCell<Driver> = RefCell::default();
    }

    fn name() -> u32 {
        DRIVER.with_borrow_mut(|driver| {
            driver.names += 1;
            driver.names
        })
    }

    extern "system" fn source(_: u32, _: i32, _: *const *const c_char, _: *const i32) {}

    extern "system" fn compile(shader: u32) {
        DRIVER.with_borrow_mut(|driver| driver.compiled.push(shader));
    }

    extern "system" fn link(program: u32) {
        DRIVER.with_borrow_mut(|driver| driver.linked.push(program));
    }

    extern "system" fn status(id: u32, _: u32, answer: *mut i32) {
        let done = DRIVER.with_borrow_mut(|driver| {
            driver.asked += 1;
            driver.linked.contains(&id) && driver.broken != id
        });
        // SAFETY: every caller passes a place for one answer.
        unsafe { answer.write(done.into()) };
    }

    extern "system" fn detach(program: u32, shader: u32) {
        DRIVER.with_borrow_mut(|driver| driver.detached.push((program, shader)));
    }

    extern "system" fn delete(id: u32) {
        DRIVER.with_borrow_mut(|driver| driver.deleted.push(id));
    }

    /// Every program has its uniforms in other places, and none has the fourth.
    extern "system" fn location(program: u32, name: *const c_char) -> i32 {
        // SAFETY: every caller passes a C string.
        let name = unsafe { CStr::from_ptr(name) };
        match UNIFORMS.iter().position(|uniform| *uniform == name) {
            Some(3) | None => -1,
            Some(place) => (program * 10 + 9).cast_signed() - i32::try_from(place).unwrap(),
        }
    }

    extern "system" fn bind(program: u32) {
        DRIVER.with_borrow_mut(|driver| driver.in_use = program);
    }

    extern "system" fn set_one(place: i32, value: i32) {
        DRIVER.with_borrow_mut(|driver| {
            let set = (driver.in_use, place, value as f32);
            driver.uniforms.push(set);
        });
    }

    extern "system" fn set_many(place: i32, _: i32, values: *const f32) {
        // SAFETY: every caller passes at least one value.
        let value = unsafe { *values };
        DRIVER.with_borrow_mut(|driver| driver.uniforms.push((driver.in_use, place, value)));
    }

    const FUNCTIONS: [(&CStr, Address); 13] = [
        (c"glShaderSource", source as Address),
        (c"glCompileShader", compile as Address),
        (c"glGetShaderiv", status as Address),
        (c"glDetachShader", detach as Address),
        (c"glDeleteShader", delete as Address),
        (c"glLinkProgram", link as Address),
        (c"glGetProgramiv", status as Address),
        (c"glGetUniformLocation", location as Address),
        (c"glUseProgram", bind as Address),
        (c"glUniform1i", set_one as Address),
        (c"glUniform2fv", set_many as Address),
        (c"glUniform4fv", set_many as Address),
        (c"glDeleteProgram", delete as Address),
    ];

    fn find(symbol: &CStr) -> Address {
        let function = FUNCTIONS.iter().find(|(name, _)| *name == symbol);
        function.map_or(std::ptr::null(), |(_, address)| *address)
    }

    /// The functions `FemtoVG` would call.
    fn functions() -> Real {
        DRIVER.set(Driver::default());
        // SAFETY: the functions above have the types that OpenGL gives them.
        let mut find = unsafe { stand_in(find) };
        Real::load(&mut find).expect("every function is there")
    }

    struct Made {
        program: u32,
        places: [i32; UNIFORMS.len()],
    }

    /// Make a program the way `FemtoVG` does.
    fn make(gl: &Real, kind: u8, glyphs: bool) -> Made {
        let glyphs = if glyphs {
            "#define ENABLE_GLYPH_TEXTURE"
        } else {
            ""
        };
        let fragment = format!(
            "#version 100\n#define EDGE_AA 1\n#define SELECT_SHADER {kind}\n{glyphs}\n\n\nvoid"
        );
        let shaders = [name(), name()];
        let mut done = 0;
        for (shader, text) in shaders.into_iter().zip(["void", &fragment]) {
            let (start, length) = (text.as_ptr().cast(), i32::try_from(text.len()).unwrap());
            (gl.shader_source)(shader, 1, &raw const start, &raw const length);
            (gl.compile_shader)(shader);
            (gl.get_shader)(shader, COMPILE_STATUS, &raw mut done);
            assert_eq!(done, 1);
        }
        let program = name();
        (gl.link_program)(program);
        (gl.get_program)(program, LINK_STATUS, &raw mut done);
        assert_eq!(done, 1);
        for shader in shaders {
            (gl.detach_shader)(program, shader);
        }
        for shader in shaders {
            (gl.delete_shader)(shader);
        }
        let places = UNIFORMS.map(|name| (gl.uniform_location)(program, name.as_ptr()));
        Made { program, places }
    }

    fn set_all(gl: &Real, made: &Made) {
        (gl.use_program)(made.program);
        (gl.uniform_1i)(made.places[1], 7);
        (gl.uniform_1i)(made.places[3], 2);
        (gl.uniform_2fv)(made.places[0], 1, [64.0, 32.0].as_ptr());
        (gl.uniform_4fv)(made.places[4], 1, [0.5, 0.0, 0.0, 0.0].as_ptr());
        (gl.use_program)(0);
    }

    #[test]
    fn the_usual_programs_are_built_all_at_once() {
        let gl = functions();
        let odd = make(&gl, 0, true); // Shaders 1 and 2, program 3.
        let colors = make(&gl, 5, false); // 4, 5 and 6.
        let text = make(&gl, 5, true); // 7, 8 and 9.
        DRIVER.with_borrow(|driver| {
            assert!(driver.compiled.is_empty() && driver.linked.is_empty());
            assert!(driver.detached.is_empty() && driver.deleted.is_empty());
        });
        // SAFETY: there is no real context here.
        unsafe { start() };
        DRIVER.with_borrow_mut(|driver| {
            assert_eq!(driver.asked, 0);
            driver.compiled.sort_unstable();
            driver.linked.sort_unstable();
            assert_eq!(driver.compiled, [4, 5, 7, 8]);
            assert_eq!(driver.linked, [6, 9]);
        });
        for made in [&text, &colors, &odd, &text] {
            set_all(&gl, made);
        }
        assert!(check().is_ok());
        DRIVER.with_borrow(|driver| {
            assert_eq!(driver.asked, 3);
            assert_eq!(driver.compiled, [4, 5, 7, 8, 1, 2]);
            assert_eq!(driver.linked, [6, 9, 3]);
            assert_eq!(driver.deleted, [7, 8, 4, 5, 1, 2]);
            // Every value goes where that program has it. The fourth has no place at all.
            let set = |program: u32| {
                let start = program.cast_signed() * 10;
                [(8, 7.0), (9, 64.0), (5, 0.5)].map(|(at, value)| (program, start + at, value))
            };
            assert_eq!(driver.uniforms, [set(9), set(6), set(3), set(9)].concat());
        });
    }

    #[test]
    fn usual_programs_are_known_by_their_first_lines() {
        for usual in [
            "#version 100\n\n#define SELECT_SHADER 5\n\n\n\nvoid",
            "#define SELECT_SHADER 5\n#define ENABLE_GLYPH_TEXTURE\n\n\nvoid",
        ] {
            assert!(is_usual(usual.as_bytes()), "{usual}");
        }
        for other in [
            "#define SELECT_SHADER 13\n\n\n\nvoid",
            "#define SELECT_SHADER 0\n#define ENABLE_GLYPH_TEXTURE\n\n\nvoid",
            "#define SELECT_SHADER 5\n\n#define CLIP_SHAPE\n\nvoid",
            "#define SELECT_SHADER 5\n\n\n#define CLIP_MASK\nvoid",
            "void",
            "",
        ] {
            assert!(!is_usual(other.as_bytes()), "{other}");
        }
    }

    #[test]
    fn programs_nobody_used_leave_nothing_behind() {
        let gl = functions();
        let made = [make(&gl, 0, true), make(&gl, 1, false)];
        // SAFETY: there is no real context here.
        unsafe { start() };
        for made in made {
            (gl.delete_program)(made.program);
        }
        DRIVER.with_borrow(|driver| {
            assert_eq!(driver.linked, [6]);
            assert_eq!(driver.detached, [(3, 1), (3, 2), (6, 4), (6, 5)]);
            assert_eq!(driver.deleted, [1, 2, 3, 4, 5, 6]);
        });
    }

    #[test]
    fn a_program_that_cannot_be_built_is_reported() {
        let gl = functions();
        let made = [make(&gl, 5, false), make(&gl, 5, true)];
        DRIVER.with_borrow_mut(|driver| driver.broken = made[1].program);
        // SAFETY: there is no real context here.
        unsafe { start() };
        set_all(&gl, &made[0]);
        assert!(check().is_ok());
        set_all(&gl, &made[1]);
        assert!(check().is_err());
        DRIVER.with_borrow(|driver| assert_eq!(driver.uniforms.len(), 3));
    }

    #[test]
    fn a_driver_without_one_of_the_functions_is_left_alone() {
        for (missing, _) in FUNCTIONS {
            let find = |symbol: &CStr| match symbol {
                _ if symbol == missing => std::ptr::null(),
                _ => find(symbol),
            };
            // SAFETY: the functions above have the types that OpenGL gives them.
            let mut given = unsafe { stand_in(find) };
            for (symbol, _) in FUNCTIONS {
                assert_eq!(given(symbol), find(symbol), "without {missing:?}");
            }
        }
    }
}
