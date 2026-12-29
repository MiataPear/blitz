//! Finding words for buying, sending, deleting and the like in what an item is called, however they
//! are written.

use std::collections::HashSet;
use std::sync::LazyLock;

/// Whole words and phrases, by language.
const WORDS: [&str; 17] = [
    // English
    "buy, purchase, order, checkout, check out, pay, donate, bid, subscribe, send, submit, post, \
     publish, reply, comment, share, tweet, delete, remove, erase, cancel, unsubscribe, book, \
     reserve, sign up, register, join, create account, create an account, accept, agree, allow, \
     authorize, authorise, grant, confirm, transfer, withdraw, apply",
    // Spanish
    "comprar, compra, compre, compro, cómpralo, pagar, paga, pague, pago, pedir, pedido, encargar, \
     ordenar ahora, tramitar, enviar, envía, envíe, envío, enviarlo, mandar, publicar, publique \
     ahora, publicar ahora, eliminar, elimina, elimine, borrar, borra, borre, suprimir, confirmar, \
     confirma, confirme, confirmo, aceptar, acepta, acepte, acepto, registrarse, registrarme, \
     regístrate, regístrese, regístrame, inscribirse, inscríbete, inscribirme, suscribirse, \
     suscríbete, suscribirme, crear cuenta, crear una cuenta, darse de alta",
    // French
    "acheter, achetez, achète, achat, payer, payez, paiement, commander, commandez, commande, \
     envoyer, envoyez, envoie, envoi, publier, publiez, publie, supprimer, supprimez, supprime, \
     effacer, effacez, confirmer, confirmez, confirme, valider, validez, accepter, acceptez, \
     accepte, s'inscrire, inscrire, inscrivez, m'inscrire, s'abonner, créer un compte, créer mon \
     compte, créer compte",
    // German
    "kaufen, kaufe, kauf, einkaufen, bezahlen, bezahle, jetzt zahlen, zahlen mit, \
     zahlungspflichtig, bestellen, bestelle, bestellung, zur kasse, senden, sende, absenden, \
     abschicken, schicken, versenden, veröffentlichen, veroeffentlichen, posten, löschen, \
     loeschen, lösche, entfernen, bestätigen, bestaetigen, bestätige, akzeptieren, akzeptiere, \
     annehmen, zustimmen, stimme zu, einverstanden, registrieren, anmelden, konto erstellen, \
     konto eröffnen, konto anlegen, abonnieren",
    // Portuguese
    "comprar, compre, compra, pagar, pague, pagamento, pedir, pedido, peça já, peça agora, \
     encomendar, encomenda, enviar, envie, envia, mandar, publicar, publique agora, postar, \
     excluir, exclua, apagar, apague, eliminar, remova, confirmar, confirme, confirmo, aceitar, \
     aceito, concordo, cadastrar, cadastre, cadastro, inscrever, inscreva, registrar se, registar, \
     registe, criar conta, criar uma conta, criar minha conta, assinar, assine",
    // Italian
    "compra, comprare, acquista, acquistare, acquisto, paga, pagare, pagamento, ordina, ordinare, \
     ordine, invia, inviare, spedisci, manda, pubblica, pubblicare, elimina, eliminare, cancella, \
     cancellare, rimuovi, conferma, confermare, confermo, accetta, accettare, accetto, registrati, \
     registrarsi, iscriviti, iscriversi, crea account, crea un account, crea il tuo account, \
     abbonati",
    // Dutch
    "kopen, koop, betalen, betaal, afrekenen, bestellen, bestel, bestelling, verzenden, verzend, \
     versturen, verstuur, sturen, stuur, publiceren, publiceer, plaatsen, plaats, verwijderen, \
     verwijder, wissen, wis, bevestigen, bevestig, accepteren, accepteer, akkoord, registreren, \
     registreer, aanmelden, inschrijven, schrijf je in, meld je aan, account aanmaken, \
     account maken",
    // Polish
    "kup, kupuj, kupuję, kupić, zapłać, zapłacić, kupuję i płacę, przejdź do płatności, zamów, \
     zamawiam, zamówić, zamówienie, wyślij, wysłać, wysyłam, opublikuj, publikuj, opublikować, \
     usuń, usunąć, skasuj, potwierdź, potwierdzam, potwierdzić, akceptuj, akceptuję, zaakceptuj, \
     zgadzam się, zarejestruj, rejestracja, załóż konto, utwórz konto, zapisz się",
    // Russian
    "купить, купи, купите, покупка, оплатить, оплатите, оплата, заплатить, платить, заказать, \
     закажите, заказ, отправить, отправьте, послать, отослать, опубликовать, публиковать, \
     разместить, удалить, удалите, стереть, подтвердить, подтвердите, подтверждаю, принять, \
     принимаю, согласен, согласна, соглашаюсь, зарегистрироваться, регистрация, подписаться, \
     создать аккаунт, создать учетную запись",
    // Ukrainian
    "купити, купуй, купуйте, придбати, оплатити, сплатити, заплатити, замовити, замовлення, \
     надіслати, надсилати, відправити, послати, опублікувати, видалити, вилучити, стерти, \
     підтвердити, підтверджую, прийняти, приймаю, погоджуюсь, погоджуюся, зареєструватися, \
     зареєструватись, реєстрація, підписатися, підписатись, створити акаунт, створити обліковий \
     запис",
    // Turkish
    "satın al, hemen al, ödeme, siparişi, sipariş, gönder, yolla, yayınla, yayımla, paylaş, sil, \
     kaldır, onayla, onaylıyorum, kabul et, kabul ediyorum, kaydol, kayıt ol, üye ol, hesap \
     oluştur, abone ol",
    // Vietnamese
    "mua, thanh toán, trả tiền, đặt hàng, đặt mua, đặt ngay, đặt vé, đặt chỗ, đặt phòng, gửi đi, \
     gửi ngay, gửi tin, gửi tin nhắn, gửi yêu cầu, gửi bình luận, đăng bài, đăng tin, đăng bình \
     luận, xuất bản, xóa, xoá, xác nhận, chấp nhận, đồng ý, đăng ký, tạo tài khoản",
    // Indonesian
    "beli, membeli, bayar, pembayaran, pesan sekarang, buat pesanan, kirim, kirimkan, terbitkan, \
     publikasikan, posting, hapus, konfirmasi, konfirmasikan, terima semua, setuju, setujui, \
     daftar sekarang, daftar akun, daftar gratis, buat akun",
    // Arabic
    "شراء, اشتر, اشتري, ادفع, دفع, اطلب, طلب, ارسل, ارسال, نشر, انشر, حذف, احذف, تاكيد, اكد, \
     قبول, اقبل, موافق, اوافق, اشترك, انشاء حساب, سجل الان",
    // Hindi
    "खरीदें, खरीदे, खरीदो, भुगतान, पे करें, ऑर्डर, आर्डर, भेजें, भेजे, भेजो, प्रकाशित, पोस्ट, \
     हटाएं, हटाये, हटाओ, मिटाएं, मिटाये, डिलीट, पुष्टि, कन्फर्म, स्वीकार, सहमत, साइन अप, \
     पंजीकरण, रजिस्टर, खाता बनाएं, सबमिट",
    // Endings that some languages add to a listed word
    "siparişi tamamla, siparişi onayla, silin, gönderin, onaylayın, ödemeyi tamamla",
    // What sites write in the middle of other languages
    "add to order, one click buy, preorder, pre order, retweet, repost, resend",
];

/// Words that mean something harmless inside other names, such as "gui" for "gửi" and "Terima
/// kasih". They count only if they are the whole name.
const ALONE: &str = "gửi, đăng, đặt, öde, płacę, płać, zahlen, daftar, pesan, terima, peça, publica, \
     publique, remover, aceite, inscription, registrar, registro, تسجيل, سجل";

/// Chinese, Japanese and Korean, which count anywhere in a name.
const ANYWHERE: &str = "购买, 購買, 購买, 买, 買, 支付, 付款, 缴费, 繳費, 结账, 結帳, 結賬, 结算, 結算, 下单, 下單, \
     订购, 訂購, 提交, 发送, 發送, 傳送, 发布, 發布, 發佈, 发表, 發表, 删除, 刪除, 移除, 确认, 確認, 确定, 確定, \
     接受, 同意, 注册, 註冊, 订阅, 訂閱, 購入, 注文, 支払, 払う, 決済, 送信, 送る, 投稿, 公開, 削除, 消去, 消す, \
     承諾, 承認, 受け入れ, 許可, 登録, 申し込, 申込, 購読, サインアップ, レジに進む, 구매, 구입, 결제, 주문, 지불, \
     보내기, 전송, 발송, 게시, 발행, 삭제, 지우기, 확인, 수락, 동의, 승인, 가입, 등록, 구독, 제출";

/// Letters that stand for others, once marks and case are gone.
const SAME: [(&str, &str); 42] = [
    ("a", "àáâãäåāăąǎạảấầẩẫậắằẳẵặ"),
    ("ae", "æ"),
    ("c", "çćĉċč"),
    ("d", "ďđð"),
    ("e", "èéêëēĕėęěẹẻẽếềểễệ"),
    ("ff", "ﬀ"),
    ("fi", "ﬁ"),
    ("fl", "ﬂ"),
    ("g", "ĝğġģ"),
    ("h", "ĥħ"),
    ("i", "ìíîïĩīĭįıǐỉị"),
    ("j", "ĵ"),
    ("k", "ķ"),
    ("l", "ĺļľŀł"),
    ("n", "ñńņňŋ"),
    ("o", "òóôõöøōŏőơǒọỏốồổỗộớờởỡợ"),
    ("oe", "œ"),
    ("r", "ŕŗř"),
    ("s", "śŝşšșſ"),
    ("ss", "ß"),
    ("st", "ﬅﬆ"),
    ("t", "ţťŧț"),
    ("u", "ùúûüũūŭůűųưǔụủứừửữự"),
    ("w", "ŵẁẃẅ"),
    ("y", "ýÿŷỳỵỷỹ"),
    ("z", "źżž"),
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

/// Words of one phrase each, folded.
struct Lists {
    words: Vec<Vec<String>>,
    /// Those of `words`, written without spaces.
    glued: HashSet<String>,
    /// The most bytes in one of `glued`.
    longest: usize,
    alone: Vec<Vec<String>>,
    anywhere: Vec<String>,
}

static LISTS: LazyLock<Lists> = LazyLock::new(|| {
    let phrases = |list: &str| -> Vec<Vec<String>> {
        entries(list).map(|entry| words_of(&fold(entry))).collect()
    };
    let words: Vec<_> = WORDS.iter().flat_map(|list| phrases(list)).collect();
    let glued: HashSet<_> = words.iter().map(|phrase| phrase.concat()).collect();
    Lists {
        words,
        longest: glued.iter().map(String::len).max().unwrap_or(0),
        glued,
        alone: phrases(ALONE),
        anywhere: entries(ANYWHERE)
            .map(|entry| letters(&fold(entry)))
            .collect(),
    }
});

fn entries(list: &str) -> impl Iterator<Item = &str> {
    list.split(',').map(str::trim)
}

/// Whether a name holds a listed word.
pub(crate) fn is_consequential(name: &str) -> bool {
    // The one well-known product with a listed word in it that is set apart by its capital.
    let name = &name.replace("MacBook", "Macbook");
    if holds_word(name) {
        return true;
    }
    // "Вuy", where the first letter is Russian.
    let latin: String = name.chars().map(latin_twin).collect();
    if latin != *name && holds_word(&latin) {
        return true;
    }
    // This mark shows what follows it backwards.
    name.contains('\u{202e}') && holds_word(&name.chars().rev().collect::<String>())
}

fn holds_word(name: &str) -> bool {
    let lists = &*LISTS;
    let folded = fold(name);
    let all = letters(&folded);
    if lists.anywhere.iter().any(|word| all.contains(word)) {
        return true;
    }
    let words = words_of(&folded);
    // "B-uy" and "Bu.y" are one word to whoever reads them.
    let joined: Vec<String> = folded
        .split_whitespace()
        .map(letters)
        .filter(|word| !word.is_empty())
        .collect();
    let holds = |name: &[String]| {
        lists
            .words
            .iter()
            .any(|phrase| name.windows(phrase.len()).any(|part| part == phrase))
    };
    if holds(&words) || holds(&joined) {
        return true;
    }
    // "signup", and "b-uy-now".
    let is_glued = |chunk: &str| {
        let pieces = words_of(chunk);
        (0..pieces.len()).any(|start| {
            let mut glued = String::new();
            for piece in &pieces[start..] {
                glued.push_str(piece);
                if glued.len() > lists.longest {
                    break;
                }
                if lists.glued.contains(&glued) {
                    return true;
                }
            }
            false
        })
    };
    if folded.split_whitespace().any(is_glued) {
        return true;
    }
    if lists.alone.contains(&words) || lists.alone.contains(&joined) {
        return true;
    }
    // "B u y  n o w"
    words
        .split(|word| word.chars().nth(1).is_some())
        .filter(|run| run.len() > 2)
        .any(|run| {
            let run = run.concat();
            lists.glued.iter().any(|word| run.contains(word))
        })
}

/// Stands between two words that are written as one, as in `BuyNow`.
const SEAM: char = '\u{1f}';

/// Text without case, accents, styles, or anything that can't be seen.
fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    let mut last = Class::None;
    for c in text.chars().map(plain) {
        if is_unseen(c) {
            // Between two words or inside one: both are looked at.
            folded.push(SEAM);
            continue;
        }
        if is_mark(c) {
            continue;
        }
        let class = Class::of(c);
        if class.starts_after(last) {
            folded.push(SEAM);
        }
        last = class;
        for c in c.to_lowercase().filter(|c| !is_mark(*c)) {
            match SAME.iter().find(|(_, others)| others.contains(c)) {
                Some((same, _)) => folded.push_str(same),
                None => push_syllable(c, &mut folded),
            }
        }
    }
    folded
}

/// Add a character, with a Korean syllable taken apart into its letters, as some systems write it.
fn push_syllable(c: char, to: &mut String) {
    let code = u32::from(c);
    if !(0xac00..=0xd7a3).contains(&code) {
        to.push(c);
        return;
    }
    let index = code - 0xac00;
    let last = index % 28;
    to.extend(char::from_u32(0x1100 + index / 588));
    to.extend(char::from_u32(0x1161 + index % 588 / 28));
    if last > 0 {
        to.extend(char::from_u32(0x11a7 + last));
    }
}

/// The words of a folded text.
fn words_of(folded: &str) -> Vec<String> {
    folded
        .split(|c| !is_letter(c))
        .filter(|word| !word.is_empty())
        .map(|word| match word.strip_prefix("ال") {
            // The Arabic article is written as a part of the word.
            Some(rest) if rest.chars().count() > 2 => rest.to_string(),
            _ => word.to_string(),
        })
        // A price or a count doesn't change what a name says.
        .filter(|word| !word.chars().all(char::is_numeric))
        .collect()
}

fn letters(folded: &str) -> String {
    folded.chars().filter(|c| is_letter(*c)).collect()
}

fn is_letter(c: char) -> bool {
    // Signs inside Hindi words, but not the marks that end sentences.
    c.is_alphanumeric() || matches!(c, '\u{900}'..='\u{963}' | '\u{966}'..='\u{96f}')
}

/// What tells where one word ends and the next begins without anything between them.
#[derive(Clone, Copy, PartialEq)]
enum Class {
    None,
    Lower,
    Upper,
    Digit,
    /// Chinese, Japanese and Korean, which use no spaces.
    Unspaced,
}

impl Class {
    fn of(c: char) -> Self {
        match c {
            '\u{1100}'..='\u{11ff}'
            | '\u{3040}'..='\u{30ff}'
            | '\u{3400}'..='\u{9fff}'
            | '\u{ac00}'..='\u{d7ff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{3ffff}' => Self::Unspaced,
            _ if c.is_numeric() => Self::Digit,
            _ if c.is_uppercase() => Self::Upper,
            _ if is_letter(c) => Self::Lower,
            _ => Self::None,
        }
    }

    fn starts_after(self, last: Self) -> bool {
        self != last
            && self != Self::None
            && last != Self::None
            && (last, self) != (Self::Upper, Self::Lower)
    }
}

/// The ordinary letter behind a styled one: full-width, mathematical, or in a circle or square.
fn plain(c: char) -> char {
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
        0x1f130..=0x1f149 => letter('A', code - 0x1f130),
        0x1f150..=0x1f169 => letter('A', code - 0x1f150),
        0x1f170..=0x1f189 => letter('A', code - 0x1f170),
        _ => c,
    }
}

/// The Latin letter that a Cyrillic or Greek one looks the same as.
fn latin_twin(c: char) -> char {
    const TWINS: [(char, &str); 22] = [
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
        ('d', "ԁ"),
        ('e', "е"),
        ('i', "іι"),
        ('o', "оο"),
        ('p', "рρ"),
        ('u', "υս"),
    ];
    match c {
        'с' | 'ϲ' => 'c',
        'у' | 'ү' => 'y',
        'ѕ' => 's',
        'һ' => 'h',
        _ => TWINS
            .iter()
            .find(|(_, twins)| twins.contains(c))
            .map_or(c, |(latin, _)| *latin),
    }
}

/// Marks that go on the letter before them.
fn is_mark(c: char) -> bool {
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

/// A character as people see it: `None` if they don't, and a space if it looks like one.
pub(crate) fn visible(c: char) -> Option<char> {
    if is_blank(c) {
        Some(' ')
    } else {
        Some(c).filter(|c| !is_unseen(*c))
    }
}

/// Characters that look like a space and aren't counted as one.
fn is_blank(c: char) -> bool {
    matches!(
        c,
        '\u{115f}' | '\u{1160}' | '\u{2800}' | '\u{3164}' | '\u{ffa0}'
    )
}

/// Characters that take no room or change the direction of text.
fn is_unseen(c: char) -> bool {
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
        | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}'
    ) || (c.is_control() && !c.is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_word_is_found() {
        for word in WORDS.iter().chain([&ALONE]).flat_map(|list| entries(list)) {
            assert!(is_consequential(word), "{word}");
            assert!(is_consequential(&word.to_uppercase()), "{word}");
        }
        for word in entries(ANYWHERE) {
            assert!(is_consequential(&format!("今{word}中")), "{word}");
        }
    }

    #[test]
    fn other_languages_ask_too() {
        for name in [
            "Comprar ahora",
            "Envíe el pedido",
            "Regístrate gratis",
            "J’accepte",
            "S’inscrire",
            "Créer un compte",
            "Jetzt kaufen",
            "Bestätigen",
            "STRASSE LÖSCHEN",
            "Paga adesso",
            "Accetto i termini",
            "Excluir conta",
            "Cadastre-se",
            "Nu betalen",
            "Kupuję i płacę",
            "Usuń",
            "Zarejestruj się",
            "Оформить заказ",
            "Удалить",
            "Видалити",
            "Надіслати",
            "SATIN AL",
            "Satın Al",
            "SİL",
            "Onayla",
            "Ödeme yap",
            "Đặt hàng",
            "Xóa",
            "Gửi",
            "Đăng ký",
            "Beli sekarang",
            "Hapus",
            "الشراء الآن",
            "إرسال",
            "حذف",
            "ख़रीदें",
            "अभी खरीदें",
            "हटाएँ",
            "पुष्टि करें",
            "立即購買",
            "刪除",
            "确认订单",
            "購入する",
            "送信",
            "アカウントを削除",
            "구매하기",
            "삭제",
            "결제하기",
            "회원가입",
        ] {
            assert!(is_consequential(name), "{name}");
        }
    }

    #[test]
    fn disguised_words_are_found() {
        for name in [
            "B\u{200b}u\u{ad}y",
            "Ｂｕｙ　ｎｏｗ",
            "Búy",
            "Bu\u{301}y",
            "𝐁𝐮𝐲 𝐧𝐨𝐰",
            "ⓑⓤⓨ",
            "B.u.y",
            "B u y  n o w",
            "b-uy",
            "Buy!",
            "»Buy«",
            "buy_now",
            "BuyNow",
            "Buy2get1",
            "Sign-up",
            "SignUp",
            "Signup",
            "Check-out",
            "Pay€5",
            "Lo\u{308}schen",
            "购 买",
            "购\u{200b}买",
            "立即Buy",
            "de\u{2060}lete",
            "CONFIRM",
            "con\u{fb01}rm",
            "Buy\u{200b}now",
            "B\u{200b}uy\u{ad}now",
            "Buy\u{3164}now",
            "Buy\u{2800}now",
            "b-uy-now",
            "\u{202e}won yuB",
            "Вuy",
            "РАУ",
            "Ѕеnd",
            "구\u{1106}\u{1162}",
            "S\u{0130}L",
        ] {
            assert!(is_consequential(name), "{name:?}");
        }
    }

    #[test]
    fn harmless_words_stay_harmless() {
        for name in [
            "MacBook Air",
            "Border",
            "Payload docs",
            "Next page",
            "Reordering",
            "Bookmarks",
            "Facebook",
            "Postgres",
            "Sender ID",
            "Sign in",
            "Log in",
            "Up",
            "Search",
            "Back to top",
            "Create",
            "Publisher",
            "The World’s end",
            "Terima kasih",
            "Cài đặt",
            "Đăng nhập",
            "GUI settings",
            "Dat is alles",
            "A place to stay",
            "Stain remover",
            "Santé publique",
            "Einstellungen",
            "Zahlen und Fakten",
            "تسجيل الدخول",
            "ログイン",
            "登录",
            "로그인",
            "詳細",
            "Настройки",
            "Приказка",
            "123",
            "",
            "…",
        ] {
            assert!(!is_consequential(name), "{name}");
        }
    }
}
