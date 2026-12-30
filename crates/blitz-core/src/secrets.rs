//! The words for passwords, card details, codes and other secrets, and how they are found however
//! they are written. The page script and the rules for agents both get them from here.

use std::collections::HashMap;
use std::sync::LazyLock;

/// Whether a question asked of the user in chat asks for a secret (password, card details,
/// security code, PIN, one-time code, API key, etc.) that must never be sent to the model.
#[must_use]
pub fn asks_for_secret(text: &str) -> bool {
    ways_to_read(text)
        .iter()
        .any(|text| text_asks_for_secret(text))
}

/// A text as it is, with letters that only look Latin made Latin, and both backwards if it holds
/// the character that turns text around.
fn ways_to_read(text: &str) -> Vec<String> {
    let mut ways = vec![text.to_string()];
    if text.contains('\u{202e}') {
        ways.push(text.chars().rev().collect());
    }
    for at in 0..ways.len() {
        let latin: String = ways[at].chars().map(latin_twin).collect();
        if latin != ways[at] {
            ways.push(latin);
        }
    }
    ways
}

/// Words that ask for a secret on their own, in a question as well as on a field.
const SECRET_SINGLE_WORDS: &[&str] = &[
    "password",
    "passwords",
    "passwd",
    "passphrase",
    "passphrases",
    "passcode",
    "passcodes",
    "pwd",
    "cvv",
    "cvc",
    "csc",
    "cid",
    "otp",
    "totp",
    "2fa",
    "mfa",
    "iban",
    "ssn",
    "passwort",
    "kennwort",
    "senha",
    "пароль",
    "пароли",
    "hasło",
    "haslo",
    "wachtwoord",
    "şifre",
    "sifre",
    "contraseña",
    "contrasena",
];

/// The same for several words in a row.
const SECRET_PHRASES: &[&str] = &[
    "card number",
    "credit card",
    "debit card",
    "bank card",
    "payment card",
    "card details",
    "card info",
    "card expiry",
    "card expiration",
    "security code",
    "one time code",
    "one time password",
    "one time passcode",
    "verification code",
    "auth code",
    "authentication code",
    "recovery code",
    "backup code",
    "confirmation code",
    "two factor code",
    "sms code",
    "email code",
    "login code",
    "4 digit code",
    "6 digit code",
    "8 digit code",
    "pin code",
    "pin number",
    "the pin",
    "your pin",
    "enter pin",
    "enter your pin",
    "atm pin",
    "card pin",
    "security pin",
    "bank pin",
    "api key",
    "api token",
    "secret key",
    "secret code",
    "private key",
    "recovery key",
    "master key",
    "ssh key",
    "client secret",
    "access token",
    "bearer token",
    "auth token",
    "refresh token",
    "session token",
    "seed phrase",
    "recovery phrase",
    "mnemonic phrase",
    "routing number",
    "account number",
    "sort code",
    "social security",
    "mot de passe",
    "code de securite",
    "codigo de seguridad",
    "numero de tarjeta",
    "numero de carte",
    "numero do cartao",
    "kreditkartennummer",
    "kreditkarte",
    "numer karty",
    "karta kredytowa",
    "код безопасности",
    "одноразовый код",
    "номер карты",
    "kata sandi",
    "kode otp",
    "kode keamanan",
    "nomor kartu",
    "كلمة المرور",
    "رقم البطاقة",
    "رمز التحقق",
];

/// The same for languages that use no spaces, found anywhere.
const SECRET_SUBSTRINGS: &[&str] = &[
    "mật khẩu",
    "mã otp",
    "mã bảo mật",
    "mã xác nhận",
    "số thẻ",
    "密码",
    "口令",
    "验证码",
    "银行卡",
    "卡号",
    "安全码",
    "私钥",
    "密钥",
    "パスワード",
    "暗証番号",
    "セキュリティコード",
    "カード番号",
    "ワンタイム",
    "秘密鍵",
    "비밀번호",
    "보안코드",
    "인증번호",
    "카드번호",
];

/// Found anywhere in what a field is called, as names in code often have no spaces: "loginpassword".
/// Only what no harmless word has in it, so not "otp", which is in "hotpot".
const FIELD_SUBSTRINGS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "passcode",
    "cardnumber",
    "creditcard",
    "debitcard",
    "securitycode",
    "verificationcode",
    "onetimecode",
    "accountnumber",
    "routingnumber",
];

/// What makes a field secret besides the lists above. In a question these can mean something
/// harmless, as in "Do you want to pin it?".
const FIELD_ENTRIES: &[&str] = &[
    "pin",
    "pass word",
    "pass phrase",
    "pass code",
    "one time pin",
    "otp code",
    "sms otp",
    "email otp",
    "user otp",
    "totp code",
    "mfa code",
    "2fa code",
    "cvv code",
    "cvc code",
    "csc code",
    "access key",
    "signing key",
    "encryption key",
    "secret token",
    "account no",
    "account num",
    "account nr",
    "acct number",
    "acct no",
    "acct num",
    "routing no",
    "routing num",
    "mat khau",
    "ma bao mat",
    "ma xac nhan",
];

/// Entries for a field that holds a part of a payment card. A form with one of these takes a card,
/// so its expiry date is the card's.
const CARD_ENTRIES: &[&str] = &[
    "card number",
    "card num",
    "card no",
    "card nr",
    "card expiry",
    "card expiration",
    "card expires",
    "card exp",
    "card month",
    "card year",
    "card code",
    "card security",
    "card verification",
    "card cvn",
    "card cvv",
    "card cvc",
    "card csc",
    "card pin",
    "credit card",
    "debit card",
    "bank card",
    "payment card",
    "cc number",
    "cc num",
    "cc no",
    "cc nr",
    "cc expiry",
    "cc exp",
    "cc month",
    "cc year",
    "cc code",
    "cc csc",
    "cvv",
    "cvc",
    "cvn",
    "csc",
    "numero de tarjeta",
    "numero de carte",
    "numero do cartao",
    "kartennummer",
    "kreditkartennummer",
    "kreditkarte",
    "numer karty",
    "karta kredytowa",
    "номер карты",
    "nomor kartu",
    "رقم البطاقة",
];

/// The expiry date of a card, but also of a passport or of milk. Secret only on a form that has one
/// of [`CARD_ENTRIES`], which only the page script can tell.
pub const CARD_EXPIRY: &[&str] = &[
    "expiry",
    "expiration",
    "expires",
    "expiry date",
    "expiration date",
    "exp",
    "exp date",
    "exp month",
    "exp year",
    "expiry month",
    "expiry year",
    "expiration month",
    "expiration year",
    "valid until",
    "valid thru",
    "valid through",
    "good thru",
    "mm yy",
    "mm yyyy",
    "ablaufdatum",
    "gültig bis",
    "date d expiration",
    "fecha de vencimiento",
    "fecha de caducidad",
    "data de validade",
    "data di scadenza",
    "vervaldatum",
    "data ważności",
    "срок действия",
    "有效期",
    "有効期限",
    "유효기간",
];

/// Every entry that makes a field secret when its words are found in a row, and whether it is about
/// a card. [`field_substrings`] come on top.
pub fn field_entries() -> impl Iterator<Item = (&'static str, bool)> {
    [SECRET_SINGLE_WORDS, SECRET_PHRASES, FIELD_ENTRIES]
        .into_iter()
        .flatten()
        .map(|entry| (*entry, false))
        .chain(CARD_ENTRIES.iter().map(|entry| (*entry, true)))
}

/// Everything that makes a field secret when it is found anywhere.
pub fn field_substrings() -> impl Iterator<Item = &'static str> {
    [SECRET_SUBSTRINGS, FIELD_SUBSTRINGS]
        .into_iter()
        .flatten()
        .copied()
}

/// Entries of [`field_entries`] without their spaces, and how many words they have.
static FIELD_LOOKUP: LazyLock<HashMap<String, usize>> = LazyLock::new(|| {
    field_entries()
        .map(|(entry, _)| {
            let words = secret_words(entry);
            (words.concat(), words.len())
        })
        .collect()
});

/// Whether a field with this name, label or other description holds a secret, which agents may
/// neither see nor fill in. `page.js` judges fields the same way, from the same lists.
#[must_use]
pub fn is_secret_field(name: &str) -> bool {
    ways_to_read(name).iter().any(|name| {
        has_any(name, field_substrings())
            || [name.clone(), apart(name)]
                .iter()
                .any(|name| has_field_entry(&secret_words(name)))
    })
}

fn has_field_entry(words: &[String]) -> bool {
    let most = FIELD_LOOKUP.values().copied().max().unwrap_or(0);
    (1..=most).any(|count| {
        words.windows(count).any(|words| {
            let run = words.concat();
            // As in "password2" and "cardNumbers".
            let bare = run.trim_end_matches(|c: char| c.is_ascii_digit());
            let one = bare.strip_suffix('s').unwrap_or(bare);
            // Written with spaces or without, so an entry can have more words than were found.
            [run.as_str(), bare, one]
                .iter()
                .any(|run| FIELD_LOOKUP.get(*run).is_some_and(|words| count <= *words))
        })
    })
}

/// Names in code with spaces between their words: `cardNo` is "card No".
fn apart(name: &str) -> String {
    let chars: Vec<char> = name.chars().map(plain).collect();
    let mut spaced = String::with_capacity(name.len() + 8);
    for (at, c) in chars.iter().enumerate() {
        let last = at.checked_sub(1).map(|at| chars[at]);
        let next = chars.get(at + 1);
        if c.is_ascii_uppercase()
            && last.is_some_and(|last| {
                last.is_ascii_lowercase()
                    || last.is_ascii_digit()
                    || (last.is_ascii_uppercase() && next.is_some_and(char::is_ascii_lowercase))
            })
        {
            spaced.push(' ');
        }
        spaced.push(*c);
    }
    spaced
}

/// Lowercase/accent/homoglyph-folded word tokenizer WITHOUT `fold()`'s camelCase or digit/letter
/// seam splitting, so `"2FA"`, `"passWord"`, `"oTp"`, `"cVv"`, `"mFa"` stay single words.
fn secret_words(text: &str) -> Vec<String> {
    let mut norm = String::with_capacity(text.len());
    for c in text.chars().filter(|c| !is_unseen(*c)).map(plain) {
        if is_mark(c) {
            continue;
        }
        for lower in c.to_lowercase().filter(|c| !is_mark(*c)) {
            match SAME.iter().find(|(_, others)| others.contains(lower)) {
                Some((same, _)) => norm.push_str(same),
                None => norm.push(lower),
            }
        }
    }
    norm.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn has_any(text: &str, mut entries: impl Iterator<Item = &'static str>) -> bool {
    // Without invisible characters, so "p\u{200b}assword" stays one word.
    let seen: String = text.chars().filter(|c| !is_unseen(*c)).map(plain).collect();
    let seen = seen.to_lowercase();
    entries.any(|entry| seen.contains(entry))
}

fn text_asks_for_secret(text: &str) -> bool {
    if has_any(text, SECRET_SUBSTRINGS.iter().copied()) {
        return true;
    }
    let words = secret_words(text);
    if words.iter().any(|w| {
        SECRET_SINGLE_WORDS
            .iter()
            .any(|s| w == &secret_words(s).join(""))
    }) {
        return true;
    }
    let padded = format!(" {} ", words.join(" "));
    SECRET_PHRASES.iter().any(|phrase| {
        let needle = secret_words(phrase).join(" ");
        padded.contains(&format!(" {needle} "))
    })
}

/// Letters that stand for others, once marks and case are gone.
pub const SAME: [(&str, &str); 49] = [
    ("a", "àáâãäåāăąǎạảấầẩẫậắằẳẵặᴀᵃᴬₐ"),
    ("ae", "æ"),
    ("c", "çćĉċčᴄᶜℂℭ"),
    ("d", "ďđðᴅᵈᴰⅆⅅ"),
    ("e", "èéêëēĕėęěẹẻẽếềểễệᴇᵉᴱₑℯℰⅇ"),
    ("ff", "ﬀ"),
    ("fi", "ﬁ"),
    ("fl", "ﬂ"),
    ("g", "ĝğġģɢᵍᴳℊ"),
    ("h", "ĥħʜʰᴴₕℋℌℍℎ"),
    ("i", "ìíîïĩīĭįıǐỉịɪⁱᴵᵢℐℑⅈℹ"),
    ("j", "ĵᴊʲᴶⱼⅉ"),
    ("k", "ķᴋᵏᴷₖ"),
    ("l", "ĺļľŀłʟˡᴸₗℒℓ"),
    ("n", "ñńņňŋɴⁿᴺₙℕ"),
    ("o", "òóôõöøōŏőơǒọỏốồổỗộớờởỡợᴏᵒᴼₒℴ"),
    ("oe", "œ"),
    ("r", "ŕŗřʀʳᴿᵣℛℜℝ"),
    ("s", "śŝşšșſꜱˢₛ"),
    ("ss", "ß"),
    ("st", "ﬅﬆ"),
    ("t", "ţťŧțᴛᵗᵀₜ"),
    ("u", "ùúûüũūŭůűųưǔụủứừửữựᴜᵘᵁᵤ"),
    ("w", "ŵẁẃẅᴡʷᵂ"),
    ("y", "ýÿŷỳỵỷỹʏʸ"),
    ("z", "źżžᴢᶻℤℨ"),
    ("b", "ʙᵇᴮℬ"),
    ("f", "ꜰᶠℱ"),
    ("m", "ᴍᵐᴹₘℳ"),
    ("p", "ᴘᵖᴾₚℙ"),
    ("q", "ǫℚ"),
    ("v", "ᴠᵛⱽᵥ"),
    ("x", "ˣₓ"),
    ("г", "ґѓ"),
    ("е", "ёѐ"),
    ("и", "йѝ"),
    ("і", "ї"),
    ("к", "ќ"),
    ("у", "ў"),
    ("ا", "أإآٱ"),
    ("و", "ؤ"),
    ("ي", "ىئی"),
    ("ك", "ک"),
    ("ه", "ة"),
    ("\u{902}", "\u{901}"),
    ("\u{916}", "\u{959}"),
    ("\u{91c}", "\u{95b}"),
    ("\u{921}", "\u{95c}"),
    ("\u{92b}", "\u{95e}"),
];

/// The ordinary letter behind a styled one: full-width, mathematical, regional, or in a circle or
/// square.
#[must_use]
pub fn plain(c: char) -> char {
    let code = u32::from(c);
    let letter = |first: char, index: u32| char::from_u32(u32::from(first) + index).unwrap_or(c);
    match code {
        _ if is_blank(c) => ' ',
        0xff01..=0xff5e => letter('!', code - 0xff01),
        0x24b6..=0x24cf => letter('A', code - 0x24b6),
        0x24d0..=0x24e9 => letter('a', code - 0x24d0),
        0x1d400..=0x1d6a3 => match (code - 0x1d400) % 52 {
            index @ 0..26 => letter('A', index),
            index => letter('a', index - 26),
        },
        0x1f1e6..=0x1f1ff => letter('A', code - 0x1f1e6),
        0x1f130..=0x1f149 => letter('A', code - 0x1f130),
        0x1f150..=0x1f169 => letter('A', code - 0x1f150),
        0x1f170..=0x1f189 => letter('A', code - 0x1f170),
        _ => c,
    }
}

/// Latin letters, each with the Cyrillic and Greek ones that look the same.
pub const TWINS: [(char, &str); 26] = [
    ('A', "АΑ"),
    ('B', "ВΒ"),
    ('C', "СϹ"),
    ('E', "ЕΕ"),
    ('H', "НΗ"),
    ('I', "ІΙ"),
    ('K', "КΚ"),
    ('M', "МΜ"),
    ('N', "Ν"),
    ('O', "ОΟ"),
    ('P', "РΡ"),
    ('S', "Ѕ"),
    ('T', "ТΤ"),
    ('Y', "УҮΥ"),
    ('a', "аα"),
    ('b', "Ьь"),
    ('c', "сϲ"),
    ('d', "ԁ"),
    ('e', "е"),
    ('h', "һ"),
    ('i', "іι"),
    ('o', "оο"),
    ('p', "рρ"),
    ('s', "ѕ"),
    ('u', "υս"),
    ('y', "уү"),
];

/// The Latin letter that a Cyrillic or Greek one looks the same as.
#[must_use]
pub fn latin_twin(c: char) -> char {
    TWINS
        .iter()
        .find(|(_, twins)| twins.contains(c))
        .map_or(c, |(latin, _)| *latin)
}

/// Marks that go on the letter before them.
#[must_use]
pub fn is_mark(c: char) -> bool {
    matches!(c,
        '\u{300}'..='\u{36f}'
        | '\u{483}'..='\u{487}'
        | '\u{610}'..='\u{61a}'
        | '\u{640}'
        | '\u{64b}'..='\u{65f}'
        | '\u{670}'
        | '\u{93c}'
        | '\u{951}'..='\u{954}'
        | '\u{1ab0}'..='\u{1aff}'
        | '\u{1dc0}'..='\u{1dff}'
        | '\u{20d0}'..='\u{20ff}'
    )
}

/// Characters that look like a space and aren't counted as one.
#[must_use]
pub fn is_blank(c: char) -> bool {
    matches!(
        c,
        '\u{115f}' | '\u{1160}' | '\u{2800}' | '\u{3164}' | '\u{ffa0}'
    )
}

/// Characters that take no room, change the direction of text, or are pictures that only a font of
/// the page knows.
#[must_use]
pub fn is_unseen(c: char) -> bool {
    matches!(c,
        '\u{ad}'
        | '\u{34f}'
        | '\u{61c}'
        | '\u{17b4}'
        | '\u{17b5}'
        | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}'
        | '\u{fff0}'..='\u{fffb}'
        | '\u{e000}'..='\u{f8ff}'
        | '\u{13430}'..='\u{1343f}'
        | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}'
        | '\u{1d159}'
        | '\u{e0000}'..='\u{e0fff}'
        | '\u{f0000}'..='\u{10ffff}'
    ) || (c.is_control() && !c.is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_fields_are_known_by_any_of_their_words() {
        for name in [
            "One-time code",
            "one_time_code",
            "oneTimeCode",
            "otp",
            "OTPCode",
            "totp",
            "mfa",
            "2FA",
            "mfaCode",
            "Auth code",
            "Authentication code",
            "Confirmation code",
            "Recovery code",
            "Backup codes",
            "SMS code",
            "Email code",
            "login-code",
            "Verification code",
            "csc",
            "cc-number",
            "ccnum",
            "ccNum",
            "cardNo",
            "Card no.",
            "cardnumber",
            "Card numbers",
            "Card expiry",
            "cc-exp",
            "IBAN",
            "SSN",
            "Account number",
            "accountNumber",
            "Routing number",
            "API key",
            "apiKey",
            "api_key",
            "PIN",
            "password2",
            "userPassword",
            "pAssword",
            "oTp",
            "Pass word",
            "p\u{200b}assword",
            "рassword",
            "\u{202e}drowssap",
            "Mật khẩu",
            "matkhau",
            "Mã xác nhận",
            "密码",
            "短信验证码",
            "パスワード",
            "비밀번호",
            "creditcardnumber",
            "txtcardnumber",
            "cardcvv",
            "cardcvc2",
            "cvvcode",
            "cvccode",
            "otpcode",
            "smsotp",
            "totpcode",
            "mfacode",
            "2facode",
            "2FACode",
            "bankaccountnumber",
            "newpassword",
            "confirmpassword",
            "loginpassword1",
            "passwordagain",
            "Kreditkartennummer",
            "mot_de_passe",
            "Contraseña",
            "Номер карты",
            "Пароль",
            "كلمة المرور",
        ] {
            assert!(is_secret_field(name), "{name} is secret");
        }
        for (entry, _) in field_entries() {
            assert!(is_secret_field(entry), "{entry} is secret");
        }
        for entry in field_substrings() {
            assert!(is_secret_field(entry), "{entry} is secret");
        }
    }

    #[test]
    fn ordinary_fields_stay_usable() {
        for name in [
            "Postal code",
            "postalCode",
            "Promo code",
            "Country code",
            "Email",
            "Username",
            "Compass",
            "Order number",
            "Name",
            "Phone number",
            "Zip code",
            "Discount code",
            "Business card design",
            "Spin",
            "Shipping",
            "Account name",
            "Expiry date",
            "Notes",
            "Search",
            "Subject",
            "Card title",
            "Tarjeta",
            "Код города",
            "邮编",
            "Company",
            "Author",
            "Option",
            "Accidents",
            "hotpot",
            "recvcount",
            "cardnotes",
            "compasscourse",
            "",
        ] {
            assert!(!is_secret_field(name), "{name} is ordinary");
        }
    }
}
