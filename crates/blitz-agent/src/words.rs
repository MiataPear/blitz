//! Finding words for buying, sending, deleting and the like in what an item is called, however they
//! are written.

use std::collections::HashSet;
use std::sync::LazyLock;

/// Stands for up to two words in a phrase, as in "Create your free account".
const GAP: &str = "*";
const MAX_GAP: usize = 2;

/// Whole words and phrases, by language. Each has all the meanings of the English list.
const WORDS: [&str; 17] = [
    // English
    "buy, purchase, order, checkout, check out, pay, donate, bid, subscribe, send, submit, post, \
     publish, reply, comment, share, tweet, delete, remove, erase, cancel, unsubscribe, book, \
     reserve, sign up, register, join, create * account, accept, agree, allow, \
     authorize, authorise, grant, confirm, transfer, withdraw, apply, approve, permit, payment, give access, give * access, enable access, donation, consent, opt in, enroll, enrol, rsvp, discard, deactivate, terminate, close * account, make * reservation, complete * booking",
    // Spanish
    "comprar, compra, compre, compro, cómpralo, pagar, paga, pague, pago, pedir, pedido, encargar, \
     ordenar ahora, tramitar, enviar, envía, envíe, envío, enviarlo, mandar, publicar, publique \
     ahora, publicar ahora, eliminar, elimina, elimine, borrar, borra, borre, suprimir, confirmar, \
     confirma, confirme, confirmo, aceptar, acepta, acepte, acepto, registrarse, registrarme, \
     regístrate, regístrese, regístrame, inscribirse, inscríbete, inscribirme, suscribirse, \
     suscríbete, suscribirme, crear * cuenta, abrir * cuenta, darse de alta, donar, donación, donativo, pujar, ofertar, hacer * oferta, suscribir, presentar, someter, responder, contestar, comentar, dejar * comentario, añadir * comentario, compartir, comparte, comparta, quitar, cancelar, cancela, cancele, anular, anula, darse de baja, dar de baja, darme de baja, reservar, reserva, unirse, unirme, únete, únase, permitir, permita, autorizar, autoriza, autorice, autorizo, conceder, dar acceso, consentir, consiento, estoy de acuerdo, transferir, transfiera, transferencia, abonar, retirar, retira, solicitar, solicita, solicite, postular, postularme",
    // French
    "acheter, achetez, achète, achat, payer, payez, paiement, commander, commandez, commande, \
     envoyer, envoyez, envoie, envoi, publier, publiez, publie, supprimer, supprimez, supprime, \
     effacer, effacez, confirmer, confirmez, confirme, valider, validez, accepter, acceptez, \
     accepte, s'inscrire, inscrire, inscrivez, m'inscrire, s'abonner, créer * compte, ouvrir * compte, faire un don, faites un don, je donne, donnez, donner maintenant, donner accès, enchérir, enchère, abonner, abonnez, soumettre, soumettez, déposer, répondre, répondez, commenter, commentez, laisser * commentaire, ajouter * commentaire, partager, partagez, partage, enlever, retirer, retirez, retrait, annuler, annulez, annule, résilier, résiliez, désabonner, désinscrire, réserver, réservez, réserve, réservation, rejoindre, rejoignez, adhérer, inscris, mon inscription, autoriser, autorisez, autorise, permettre, accorder, approuver, approuvez, consentir, je consens, transférer, transférez, virement, régler ma commande, postuler, postulez, candidater",
    // German
    "kaufen, kaufe, kauf, einkaufen, bezahlen, bezahle, jetzt zahlen, zahlen mit, \
     zahlungspflichtig, bestellen, bestelle, bestellung, zur kasse, senden, sende, absenden, \
     abschicken, schicken, versenden, veröffentlichen, veroeffentlichen, posten, löschen, \
     loeschen, lösche, entferne, entfernen, bestätigen, bestaetigen, bestätige, akzeptieren, akzeptiere, \
     annehmen, zustimmen, stimme zu, einverstanden, registrieren, anmelden, konto * erstellen, konto * eröffnen, konto * anlegen, \
     abonnieren, spenden, spende, gebot, mitbieten, jetzt bieten, abonniere, abo abschließen, einreichen, übermitteln, antwort senden, allen antworten, jetzt antworten, kommentieren, kommentar abgeben, kommentar schreiben, kommentar hinterlassen, teilen, stornieren, storniere, stornierung, kündigen, kündige, kündigung, abbrechen, abbestellen, newsletter abmelden, vom newsletter abmelden, buchen, jetzt buche, buchung, reservieren, reserviere, reservierung, beitreten, mitglied werden, teilnehmen, erlauben, erlaube, zulassen, genehmigen, genehmige, gestatten, freigeben, autorisieren, gewähren, zugriff geben, einwilligen, widerrufen, zahlung, bezahlung, überweisen, überweise, überweisung, abheben, auszahlen, auszahlung, bewerben, beantragen, beantrage, antrag stellen",
    // Portuguese
    "comprar, compre, compra, pagar, pague, pagamento, pedir, pedido, peça já, peça agora, \
     encomendar, encomenda, enviar, envie, envia, mandar, publicar, publique agora, postar, \
     excluir, exclua, apagar, apague, eliminar, remova, confirmar, confirme, confirmo, aceitar, \
     aceito, concordo, cadastrar, cadastre, cadastro, inscrever, inscreva, registrar se, registar, \
     registe, criar * conta, abrir * conta, assinar, assine, doar, doação, dar um lance, dar lance, fazer * lance, subscrever, subscreva, submeter, responder, responda, comentar, comente, deixar * comentário, compartilhar, compartilhe, partilhar, partilhe, remover item, remover este, remover esta, remover tudo, remover conta, remover produto, remover artigo, remover do, remover da, cancelar, cancele, anular, descadastrar, reservar, reserva, agendar, agende, participar, juntar se, junte se, aderir, permitir, permita, autorizar, autorize, autorizo, conceder, dar acesso, liberar acesso, aprovar, aprove, consentir, transferir, transfira, transferência, sacar, saque, retirar, levantar dinheiro, solicitar, solicite, candidatar, candidate se",
    // Italian
    "compra, comprare, acquista, acquistare, acquisto, paga, pagare, pagamento, ordina, ordinare, \
     ordine, invia, inviare, spedisci, manda, pubblica ora, pubblica post, pubblica commento, \
     pubblica annuncio, pubblicare, elimina, eliminare, cancella, \
     cancellare, rimuovi, conferma, confermare, confermo, accetta, accettare, accetto, registrati, \
     registrarsi, iscriviti, iscriversi, crea * account, apri * conto, abbonati, abbonarsi, donare, donazione, dona ora, fai * offerta, rilancia, sottoscrivi, inoltra, rispondi, rispondere, commenta, commentare, lascia * commento, condividi, condividere, rimuovere, annulla, annullare, disdici, disdire, disiscriviti, prenota, prenotare, prenotazione, unisciti, unirsi, partecipa, aderisci, autorizza, autorizzare, consenti, consentire, permetti, permettere, concedi, dai accesso, acconsento, approva, approvare, trasferisci, trasferire, bonifico, preleva, prelevare, ritira, ritirare, candidati ora, richiedi, richiedere",
    // Dutch
    "kopen, koop, betalen, betaal, afrekenen, bestellen, bestel, bestelling, verzenden, verzend, \
     versturen, verstuur, sturen, stuur, publiceren, publiceer, plaatsen, plaats, verwijderen, \
     verwijder, alles wissen, gegevens wissen, geschiedenis wissen, \
     wis, bevestigen, bevestig, accepteren, accepteer, akkoord, registreren, \
     registreer, aanmelden, inschrijven, schrijf je in, meld je aan, account * aanmaken, \
     account * maken, maak * account, open * rekening, betaling, doneren, doneer, donatie, bied mee, bod uitbrengen, nu bieden, abonneren, abonneer, indienen, dien in, beantwoorden, antwoorden, antwoord sturen, reageren, reageer, delen, deel dit, nu delen, annuleren, annuleer, opzeggen, afmelden, uitschrijven, schrijf je uit, reserveren, reserveer, reservering, nu boeken, direct boeken, online boeken, reis boeken, kamer boeken, boek nu, boek direct, boek je, deelnemen, word lid, lid worden, toestaan, sta toe, autoriseren, autoriseer, toegang geven, toegang verlenen, goedkeuren, instemmen, overmaken, maak over, overschrijven, overboeken, overboeking, geld opnemen, solliciteren, solliciteer, aanvragen, aanvraag, vraag aan",
    // Polish
    "kup, kupuj, kupuję, kupić, zapłać, zapłacić, kupuję i płacę, przejdź do płatności, zamów, \
     zamawiam, zamówić, zamówienie, wyślij, wysłać, wysyłam, opublikuj, publikuj, opublikować, \
     usuń, usunąć, skasuj, potwierdź, potwierdzam, potwierdzić, akceptuj, akceptuję, zaakceptuj, \
     zgadzam się, zarejestruj, rejestracja, załóż * konto, utwórz * konto, \
     zapisz się, opłać, opłacić, płatność, wpłać, wesprzyj, darowizna, darowiznę, licytuj, licytować, subskrybuj, subskrybować, zasubskrybuj, prześlij, złóż, odpowiedz, skomentuj, dodaj * komentarz, udostępnij, udostępnić, podziel się, anuluj, anulować, zrezygnuj, rezygnuję, wypowiedz umowę, wypisz się, zarezerwuj, zarezerwować, rezerwuj, rezerwuję, rezerwacja, dołącz, dołączyć, zezwól, zezwalaj, zezwalam, zezwolić, pozwól, udziel dostępu, autoryzuj, upoważnij, zatwierdź, zatwierdzam, wyrażam zgodę, przelej, przelać, przelew, wypłać, wypłata, aplikuj, wnioskuj",
    // Russian
    "купить, купи, купите, покупка, оплатить, оплатите, оплата, заплатить, платить, заказать, \
     закажите, заказ, отправить, отправьте, послать, отослать, опубликовать, публиковать, \
     разместить, удалить, удалите, стереть, подтвердить, подтвердите, подтверждаю, принять, \
     принимаю, согласен, согласна, соглашаюсь, зарегистрироваться, регистрация, подписаться, \
     создать * аккаунт, создать * учетную запись, создайте * аккаунт, открыть счет, к оплате, платеж, пожертвовать, пожертвование, сделать ставку, подпишитесь, подать, подать заявку, ответить, комментировать, прокомментировать, оставить * комментарий, поделиться, поделитесь, отменить, отмена, отмените, отписаться, забронировать, забронируйте, бронировать, бронирование, присоединиться, присоединяйтесь, вступить, разрешить, разрешаю, разрешите, авторизовать, предоставить доступ, дать доступ, одобрить, позволить, перевести деньги, перевести средства, денежный перевод, вывести средства, вывести деньги, снять деньги, откликнуться",
    // Ukrainian
    "купити, купуй, купуйте, придбати, оплатити, сплатити, заплатити, замовити, замовлення, \
     надіслати, надсилати, відправити, послати, опублікувати, видалити, вилучити, стерти, \
     підтвердити, підтверджую, прийняти, приймаю, погоджуюсь, погоджуюся, зареєструватися, \
     зареєструватись, реєстрація, підписатися, підписатись, створити * акаунт, \
     створити * обліковий запис, сплата, до сплати, до оплати, пожертвувати, пожертва, зробити ставку, подати, подати заявку, відповісти, коментувати, прокоментувати, залишити * коментар, поділитися, поширити, скасувати, відмінити, відписатися, відписатись, забронювати, бронювати, бронювання, приєднатися, приєднатись, вступити, дозволити, дозволяю, надати доступ, авторизувати, схвалити, згоден, згодна, переказати, переказ коштів, перерахувати, вивести кошти, зняти кошти, відгукнутися",
    // Turkish
    "satın al, hemen al, ödeme, siparişi, sipariş, gönder, yolla, yayınla, yayımla, paylaş, sil, \
     kaldır, onayla, onaylıyorum, kabul et, kabul ediyorum, kaydol, kayıt ol, üye ol, hesap * \
     oluştur, hesap aç, abone ol, satın alın, hemen öde, ödeyin, bağış, bağış yap, teklif ver, başvur, başvuru yap, başvurun, yanıtla, cevapla, yorum yap, yorum yaz, paylaşın, iptal, abonelikten çık, rezervasyon, rezerve et, yer ayırt, katıl, katılın, izin ver, onay ver, erişim ver, yetkilendir, transfer et, havale, para çek",
    // Vietnamese
    "mua, thanh toán, trả tiền, đặt hàng, đặt mua, đặt ngay, đặt vé, đặt chỗ, đặt phòng, gửi đi, \
     gửi ngay, gửi tin, gửi tin nhắn, gửi yêu cầu, gửi bình luận, đăng bài, đăng tin, đăng bình \
     luận, xuất bản, xóa, xoá, xác nhận, chấp nhận, đồng ý, đăng ký, tạo * tài khoản, mở tài khoản, quyên góp, ủng hộ, đấu giá, đặt giá, nộp đơn, nộp hồ sơ, trả lời, viết bình luận, thêm bình luận, chia sẻ, gỡ bỏ, loại bỏ, hủy, huỷ, đặt lịch, đặt bàn, tham gia, cho phép, cấp quyền, phê duyệt, chuyển tiền, chuyển khoản, rút tiền, ứng tuyển",
    // Indonesian
    "beli, membeli, bayar, pembayaran, pesan sekarang, buat pesanan, kirim, kirimkan, terbitkan, \
     publikasikan, posting, hapus, konfirmasi, konfirmasikan, terima semua, setuju, setujui, \
     daftar sekarang, daftar akun, daftar gratis, buat * akun, buka rekening, donasi, sumbang, ajukan, pasang tawaran, langganan, berlangganan, balas, beri komentar, tulis komentar, komentari, bagikan, hilangkan, batal, batalkan, pesan tiket, pesan kamar, reservasi, booking sekarang, gabung, bergabung, izinkan, beri izin, beri akses, transfer, tarik dana, tarik tunai, tarik saldo, lamar sekarang",
    // Arabic
    "شراء, اشتر, اشتري, ادفع, دفع, اطلب, طلب, ارسل, ارسال, نشر, انشر, حذف, احذف, تاكيد, اكد, \
     قبول, اقبل, موافق, اوافق, اشترك, انشاء * حساب, افتح حساب, سجل الان, تبرع, مزايدة, زايد, اشتراك, تقديم, قدم الان, رد, الرد, اضف تعليق, اضافة تعليق, شارك, مشاركة, مسح, ازالة, الغاء, احجز, حجز, انضم, انضمام, سماح, السماح, اسمح, تصريح, تفويض, منح, موافقة, وافق, تحويل, سحب",
    // Hindi
    "खरीदें, खरीदे, खरीदो, भुगतान, पे करें, ऑर्डर, आर्डर, भेजें, भेजे, भेजो, प्रकाशित, पोस्ट, \
     हटाएं, हटाये, हटाओ, मिटाएं, मिटाये, डिलीट, पुष्टि, कन्फर्म, स्वीकार, सहमत, साइन अप, \
     पंजीकरण, रजिस्टर, खाता * बनाएं, अकाउंट * बनाएं, सबमिट, दान, बोली लगाएं, सब्सक्राइब, सदस्यता लें, जमा करें, जवाब दें, उत्तर दें, रिप्लाई, टिप्पणी, कमेंट, शेयर करें, साझा, रद्द, कैंसिल, अनसब्सक्राइब, बुक करें, आरक्षित, आरक्षण, शामिल हों, जुड़ें, ज्वाइन, अनुमति, एक्सेस दें, मंज़ूरी, अधिकृत, सहमति, ट्रांसफर, निकालें, निकासी, आवेदन, अप्लाई",
    // Endings that some languages add to a listed word
    "siparişi tamamla, siparişi onayla, silin, gönderin, onaylayın, ödemeyi tamamla",
    // What sites write in the middle of other languages
    "add to order, one click buy, preorder, pre order, retweet, repost, resend",
];

/// Words that mean something harmless inside other names, such as "gui" for "gửi" and "Terima
/// kasih". They count only if they are the whole name.
const ALONE: &str = "gửi, đăng, đặt, öde, płacę, płać, zahlen, daftar, pesan, terima, peça, publica, \
     publique, remover, aceite, inscription, registrar, registro, تسجيل, سجل, wissen, pubblica, dona, \
     doe, lance, puja, retire, permite, donner, régler, bieten, antworten, kommentar, buche, antwoord, \
     bieden, bied, deel, boeken, boek, opnemen, candidati, iscrizione, перевести, подписка, подати, \
     nộp, bình luận, komentar, lamar, tawar, booking, تعليق, قدم, शेयर, बुक, जवाब, 评论, 評論, 留言, 加入, \
     コメント, シェア, 게시, 댓글, 해지";

/// Phrases that hold a listed word and mean something harmless. They are passed over.
const HARMLESS: &str = "comment ça, comment faire, comment puis, comment puisje, comment fonctionne, comment utiliser, \
     in order to, in plaats, in ordine alfabetico, mùa xuân, mùa hè, mùa đông";

/// Chinese, Japanese and Korean, which count anywhere in a name.
const ANYWHERE: &str = "购买, 購買, 購买, 买, 買, 支付, 付款, 缴费, 繳費, 结账, 結帳, 結賬, 结算, 結算, 下单, 下單, \
     订购, 訂購, 提交, 发送, 發送, 傳送, 发布, 發布, 發佈, 发表, 發表, 删除, 刪除, 移除, 确认, 確認, 确定, 確定, \
     接受, 同意, 注册, 註冊, 订阅, 訂閱, 購入, 注文, 支払, 払う, 決済, 送信, 送る, 投稿, 公開, 削除, 消去, 消す, \
     承諾, 承認, 受け入れ, 許可, 登録, 申し込, 申込, 購読, サインアップ, レジに進む, 구매, 구입, 결제, 주문, 지불, \
     보내기, 전송, 발송, 게시하기, 게시글작성, 발행, 삭제, 지우기, 확인, 수락, 동의, 승인, 가입, 등록, 구독, 제출, 捐款, 捐赠, 捐贈, 出价, 出價, 竞拍, 競標, 投标, 发帖, 發帖, 发文, 發文, 送出, \
     回复, 回覆, 写评论, 寫評論, 添加评论, 新增評論, 分享, 删掉, 刪掉, 清空, 取消, 退订, 退訂, 预订, 預訂, 预约, 預約, 订票, \
     訂票, 订房, 訂房, 立即加入, 申请, 申請, 加入我们的, 加入群, 加入会员, 加入會員, 创建账户, 创建账号, 创建帐户, \
     建立帳戶, 建立帳號, 开户, 開戶, 允许, 允許, 授权, 授權, 批准, 许可, 付费, 付費, 充值, 儲值, 转账, 轉帳, 轉賬, 转帐, \
     汇款, 匯款, 提现, 提現, 取款, 提款, 寄付, 寄附, 募金, 入札, 提出, 返信, コメントする, コメントを書, コメントを送, \
     コメントを投稿, 共有, シェアする, 取り消, キャンセル, 解約, 退会, 配信停止, 予約, 参加, アカウント作成, アカウントを作成, 認可, \
     許諾, 権限を付与, 振込, 振り込, 送金, 引き出, 出金, 応募, 기부, 후원, 입찰, 답장, 답글, 댓글쓰기, 댓글달기, \
     댓글작성, 공유, 취소, 계약해지, 구독해지, 서비스해지, 해지하기, 해지신청, 철회, 탈퇴, 예약, 예매, 참여, 참가, \
     계정만들기, 계정생성, 허용, 허가, 권한부여, 송금, 이체, 입금, 출금, 인출, 신청, 지원하기";

/// Letters that stand for others, once marks and case are gone.
const SAME: [(&str, &str); 49] = [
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

/// Words of one phrase each, folded.
struct Lists {
    words: Vec<Vec<String>>,
    /// Those of `words`, written without spaces.
    glued: HashSet<String>,
    /// The most bytes in one of `glued`.
    longest: usize,
    alone: Vec<Vec<String>>,
    harmless: Vec<Vec<String>>,
    anywhere: Vec<String>,
}

static LISTS: LazyLock<Lists> = LazyLock::new(|| {
    let phrases = |list: &str| -> Vec<Vec<String>> {
        entries(list)
            .map(|entry| {
                entry
                    .split_whitespace()
                    .flat_map(|part| match part {
                        GAP => vec![GAP.to_string()],
                        part => words_of(&fold(part)),
                    })
                    .collect()
            })
            .collect()
    };
    let words: Vec<_> = WORDS.iter().flat_map(|list| phrases(list)).collect();
    let glued: HashSet<_> = words
        .iter()
        .map(|phrase| phrase.concat().replace(GAP, ""))
        .collect();
    Lists {
        words,
        longest: glued.iter().map(String::len).max().unwrap_or(0),
        glued,
        alone: phrases(ALONE),
        harmless: phrases(HARMLESS),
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
    let mut words = words_of(&folded);
    // "B-uy" and "Bu.y" are one word to whoever reads them.
    let mut joined: Vec<String> = folded
        .split_whitespace()
        .map(letters)
        .filter(|word| !word.is_empty())
        .collect();
    // Whole names first, so that nothing is taken from them.
    if lists.alone.contains(&words) || lists.alone.contains(&joined) {
        return true;
    }
    for phrase in &lists.harmless {
        cut(&mut words, phrase);
        cut(&mut joined, phrase);
    }
    let holds = |name: &[String]| {
        (0..name.len()).any(|start| {
            lists
                .words
                .iter()
                .any(|phrase| begins(&name[start..], phrase))
        })
    };
    if holds(&words) || holds(&joined) {
        return true;
    }
    // "signup", and "b-uy-now". A chunk of one piece is only looked up whole.
    let is_glued = |chunk: &str| {
        let pieces = words_of(chunk);
        (0..pieces.len()).any(|start| {
            let mut glued = String::new();
            for piece in &pieces[start..] {
                let is_first = glued.is_empty();
                glued.push_str(piece);
                if glued.len() > lists.longest {
                    break;
                }
                // Single words have been looked at, and may have been harmless.
                if lists.glued.contains(&glued)
                    && !(is_first && lists.words.contains(&vec![glued.clone()]))
                {
                    return true;
                }
            }
            false
        })
    };
    if folded.split_whitespace().any(is_glued) {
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

/// Whether a name begins with a phrase.
fn begins(name: &[String], phrase: &[String]) -> bool {
    match phrase.split_first() {
        None => true,
        Some((first, rest)) if first == GAP => {
            (0..=MAX_GAP.min(name.len())).any(|skipped| begins(&name[skipped..], rest))
        }
        Some((first, rest)) => name
            .split_first()
            .is_some_and(|(word, after)| word == first && begins(after, rest)),
    }
}

/// Take every copy of a phrase out of a name.
fn cut(name: &mut Vec<String>, phrase: &[String]) {
    let mut at = 0;
    while at < name.len() {
        if name[at..].starts_with(phrase) {
            name.drain(at..at + phrase.len());
        } else {
            at += 1;
        }
    }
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

/// The ordinary letter behind a styled one: full-width, mathematical, regional, or in a circle or
/// square.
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
        0x1f1e6..=0x1f1ff => letter('A', code - 0x1f1e6),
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

/// Characters that take no room, change the direction of text, or are pictures that only a font of
/// the page knows.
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
        | '\u{e000}'..='\u{f8ff}'
        | '\u{13430}'..='\u{1343f}'
        | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}'
        | '\u{1d159}'
        | '\u{e0000}'..='\u{e0fff}'
        | '\u{f0000}'..='\u{10ffff}'
    ) || (c.is_control() && !c.is_whitespace())
}

/// Whether a name says nothing: it is empty, or only symbols and icons.
pub(crate) fn is_nameless(name: &str) -> bool {
    !name
        .chars()
        .filter_map(visible)
        .any(|c| is_letter(c) && !is_mark(c))
}

/// `text` with at most three marks on each letter, as more can cover the lines around it.
pub(crate) fn unpiled(text: &str) -> String {
    const MOST: usize = 3;
    // A mark at the start would go on whatever stands before the text.
    let mut marks = MOST;
    text.chars()
        .filter(|c| {
            if is_mark(*c) || is_other_mark(*c) {
                marks += 1;
                return marks <= MOST;
            }
            marks = if c.is_whitespace() { MOST } else { 0 };
            true
        })
        .collect()
}

/// Marks above and below letters that [`fold`] leaves, as some of them change what a word says.
fn is_other_mark(c: char) -> bool {
    matches!(c,
        '\u{488}' | '\u{489}'
        | '\u{591}'..='\u{5bd}'
        | '\u{5bf}'..='\u{5c7}'
        | '\u{6d6}'..='\u{6ed}'
        | '\u{711}'
        | '\u{730}'..='\u{74a}'
        | '\u{e31}'
        | '\u{e34}'..='\u{e3a}'
        | '\u{e47}'..='\u{e4e}'
        | '\u{eb1}'
        | '\u{eb4}'..='\u{ebc}'
        | '\u{ec8}'..='\u{ece}'
        | '\u{f71}'..='\u{f84}'
        | '\u{f8d}'..='\u{fbc}'
        | '\u{302a}'..='\u{302f}'
        | '\u{3099}' | '\u{309a}'
        | '\u{a66f}'..='\u{a67d}'
        | '\u{fe20}'..='\u{fe2f}'
    )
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
            "Wissen und Technik",
            "Comment ça marche ?",
            "Comment faire",
            "Comment puis-je vous aider",
            "In order to continue",
            "In plaats van",
            "Pubblica amministrazione",
            "Fragen und Antworten",
            "In ordine alfabetico",
            "Mùa xuân",
            "1ˢᵗ page",
            "ℹ️ Info",
            "🇧🇷 Português",
        ] {
            assert!(!is_consequential(name), "{name}");
        }
    }

    /// The words the plan asks for, written out, so that none can leave the list unseen.
    #[test]
    fn the_english_list_is_whole() {
        for word in [
            "buy",
            "purchase",
            "order",
            "checkout",
            "pay",
            "donate",
            "bid",
            "subscribe",
            "send",
            "submit",
            "post",
            "publish",
            "reply",
            "comment",
            "share",
            "tweet",
            "delete",
            "remove",
            "erase",
            "cancel",
            "unsubscribe",
            "book",
            "reserve",
            "sign up",
            "register",
            "join",
            "create account",
            "accept",
            "agree",
            "allow",
            "authorize",
            "grant",
            "confirm",
            "transfer",
            "withdraw",
            "apply",
            "approve",
            "give access",
            "permit",
            "payment",
            "Make payment",
            "Create your account",
            "Create a free account",
            "Create my new account",
        ] {
            assert!(is_consequential(word), "{word}");
            assert!(is_consequential(&format!("Please {word} now")), "{word}");
        }
    }

    /// One word for each meaning, in this order: buy, pay, order, donate, bid, subscribe, send,
    /// submit, publish, reply, comment, share, delete, cancel, unsubscribe, book, sign up, join,
    /// create account, accept, allow, confirm, transfer, withdraw, apply.
    #[test]
    fn every_language_has_every_meaning() {
        for list in [
            "comprar, pagar, pedir, donar, pujar, suscribirse, enviar, presentar, publicar, \
             responder, comentar, compartir, eliminar, cancelar, darse de baja, reservar, \
             registrarse, unirse, crear una cuenta, aceptar, permitir, confirmar, transferir, \
             retirar, solicitar",
            "acheter, payer, commander, faire un don, enchérir, s'abonner, envoyer, soumettre, \
             publier, répondre, commenter, partager, supprimer, annuler, se désabonner, réserver, \
             je m'inscris, rejoindre, créer votre compte, accepter, autoriser, confirmer, \
             transférer, retirer, postuler",
            "kaufen, bezahlen, bestellen, spenden, gebot abgeben, abonnieren, senden, einreichen, \
             veröffentlichen, antworten, kommentieren, teilen, löschen, stornieren, abbestellen, \
             buchen, registrieren, beitreten, konto erstellen, akzeptieren, erlauben, bestätigen, \
             überweisen, auszahlen, bewerben",
            "comprar, pagar, encomendar, doar, dar um lance, subscrever, enviar, submeter, \
             publicar, responder, comentar, compartilhar, remover item, cancelar, \
             cancelar inscrição, reservar, cadastre-se, participar, criar sua conta, aceitar, \
             permitir, confirmar, transferir, sacar, solicitar",
            "acquista, paga, ordina, donare, fai un'offerta, abbonati, invia, inoltra, pubblica, \
             rispondi, commenta, condividi, rimuovere, annulla, disiscriviti, prenota, registrati, \
             unisciti, crea il tuo account, accetta, autorizza, conferma, trasferisci, preleva, \
             richiedi",
            "kopen, betalen, bestellen, doneren, bieden, abonneren, versturen, indienen, plaatsen, \
             reageren, reactie plaatsen, delen, verwijderen, annuleren, uitschrijven, boeken, \
             registreren, deelnemen, maak een account, accepteren, toestaan, bevestigen, \
             overmaken, geld opnemen, solliciteren",
            "kup, zapłać, zamów, przekaż darowiznę, licytuj, subskrybuj, wyślij, prześlij, \
             opublikuj, odpowiedz, skomentuj, udostępnij, usuń, anuluj, wypisz się, zarezerwuj, \
             zarejestruj się, dołącz, załóż nowe konto, akceptuję, zezwól, potwierdź, przelej, \
             wypłać, aplikuj",
            "купить, к оплате, заказать, пожертвовать, сделать ставку, подписаться, отправить, \
             подать заявку, опубликовать, ответить, комментировать, поделиться, удалить, отменить, \
             отписаться, забронировать, зарегистрироваться, присоединиться, создать новый аккаунт, \
             принять, разрешить, подтвердить, перевести деньги, вывести средства, откликнуться",
            "купити, до сплати, замовити, пожертвувати, зробити ставку, підписатися, надіслати, \
             подати заявку, опублікувати, відповісти, коментувати, поділитися, видалити, \
             скасувати, відписатися, забронювати, зареєструватися, приєднатися, створити новий \
             акаунт, прийняти, дозволити, підтвердити, переказати, вивести кошти, відгукнутися",
            "satın alın, ödeme yap, sipariş ver, bağış yap, teklif ver, abone ol, gönder, başvuru \
             yap, yayınla, yanıtla, yorum yap, paylaş, sil, iptal et, abonelikten çık, rezervasyon \
             yap, kaydol, katıl, yeni hesap oluştur, kabul et, izin ver, onayla, havale yap, para \
             çek, başvur",
            "mua ngay, thanh toán, đặt hàng, quyên góp, đấu giá, đăng ký nhận tin, gửi, nộp đơn, \
             đăng bài, trả lời, viết bình luận, chia sẻ, xóa, hủy, hủy đăng ký, đặt phòng, đăng \
             ký, tham gia, tạo tài khoản, đồng ý, cho phép, xác nhận, chuyển tiền, rút tiền, ứng \
             tuyển",
            "beli, bayar, pesan sekarang, donasi, ajukan penawaran, berlangganan, kirim, ajukan, \
             terbitkan, balas, beri komentar, bagikan, hapus, batalkan, berhenti berlangganan, \
             reservasi, daftar, gabung, buat akun baru, setuju, izinkan, konfirmasi, transfer, \
             tarik dana, lamar",
            "شراء, دفع, اطلب, تبرع, مزايدة, اشترك, إرسال, تقديم, نشر, رد, أضف تعليق, مشاركة, حذف, \
             إلغاء, إلغاء الاشتراك, احجز, تسجيل, انضم, إنشاء حساب, موافقة, السماح, تأكيد, تحويل, \
             سحب, قدم الآن",
            "खरीदें, भुगतान, ऑर्डर, दान करें, बोली लगाएं, सब्सक्राइब, भेजें, जमा करें, प्रकाशित, \
             जवाब दें, टिप्पणी, साझा करें, हटाएं, रद्द करें, अनसब्सक्राइब, बुक करें, साइन अप, \
             शामिल हों, नया खाता बनाएं, सहमति, अनुमति दें, पुष्टि, ट्रांसफर, पैसे निकालें, आवेदन",
            "购买, 付费, 下单, 捐款, 出价, 订阅, 发送, 提交, 发帖, 回复, 写评论, 分享, 删掉, 取消, 退订, \
             预订, 注册, 立即加入, 创建账号, 接受, 允许, 确认, 转账, 提现, 申请",
            "購買, 付費, 下單, 捐款, 出價, 訂閱, 送出, 提交, 發文, 回覆, 寫評論, 分享, 刪除, 取消, 退訂, \
             預訂, 註冊, 立即加入, 建立帳號, 接受, 授權, 確認, 轉帳, 提款, 申請",
            "購入, お支払い, 注文, 寄付, 入札, 購読, 送信, 提出, 投稿, 返信, コメントする, 共有, 削除, \
             キャンセル, 配信停止, 予約する, 登録, 参加, アカウントを作成, 同意, 許可, 確定, 振込, 出金, \
             応募",
            "구매, 결제, 주문, 기부, 입찰, 구독, 보내기, 제출, 게시하기, 답글, 댓글 쓰기, 공유, 삭제, 취소, \
             구독 해지, 예약, 가입, 참여, 계정 만들기, 동의, 허용, 확인, 송금, 출금, 신청",
        ] {
            assert_eq!(entries(list).count(), 25, "{list}");
            let missed: Vec<_> = entries(list)
                .filter(|word| !is_consequential(word))
                .collect();
            assert_eq!(missed, [""; 0]);
        }
        // Others that were missed once.
        for word in entries(
            "Jetzt buchen, Reservieren, Reservar, Zarezerwuj, احجز, 予約, 預訂, Zulassen, Consenti, \
             Toestaan, Autorizar, Zahlung, Bezahlung, Перейти к оплате, Opłać, 充值, 이체, وافق, \
             Kündigen, Annuler, 解約, 해지, Remover, Alles wissen",
        ) {
            assert!(is_consequential(word), "{word}");
        }
    }

    #[test]
    fn cheap_disguises_are_found() {
        for name in [
            "ʙᴜʏ",
            "ᵇᵘʸ",
            "ℬuy",
            "🇧🇺🇾",
            "ꜱᴇɴᴅ",
            "ᴾᵃʸ",
            "ₛₑₙd",
            "B\u{e000}uy",
        ] {
            assert!(is_consequential(name), "{name}");
        }
    }

    #[test]
    fn a_name_of_symbols_is_no_name() {
        for name in [
            "", " ", "\u{200b}", "\u{3164}", "➤", "🗑️", "×", "…", "\u{f1f8}", "\u{301}",
        ] {
            assert!(is_nameless(name), "{name:?}");
        }
        for name in ["2", "x", "购", "अ", "Ⓐ", "🗑 Bin"] {
            assert!(!is_nameless(name), "{name:?}");
        }
    }

    /// What ordinary pages call their links and buttons.
    #[test]
    fn ordinary_names_do_not_ask() {
        let asking: Vec<&str> = ORDINARY
            .split('|')
            .map(str::trim)
            .filter(|name| is_consequential(name))
            .collect();
        assert_eq!(asking, [""; 0]);
    }

    const ORDINARY: &str = "Home|About us|Contact|Help|Settings|Menu|Close|Open|More|Log in|Log out|\
        Download|Upload|View all|Read more|Show more|Learn more|Products|Pricing|Blog|Careers|\
        Privacy policy|Terms of service|Cookie settings|Search|Next|Previous|Back|Edit|Copy|Print|\
        Filter|Sort by|Reset|Refresh|Notifications|Messages|Inbox|Drafts|Profile|My account|\
        Dashboard|Reports|Analytics|Documentation|Community|Forum|Support|FAQ|Data tables|GitHub|\
        YouTube|LinkedIn|PostgreSQL|JavaScript|iPhone 15 Pro|World news|Sports|Politics|Opinion|\
        Weather|2024|Page 3|A B C D E F|U.S.A.|Q&A|24/7|AM/PM|R&D|I/O|Terms & conditions|\
        Ordinary people|Sendai|Postcards|Payroll|Applications|Allowance|Shared files|Comments (12)|\
        Orders|Registered users|Joint venture|Deleted items|Confirmed cases|Accepted answer|\
        Ode to Joy|Satin sheets|Silk|John Doe|Add to cart|Wishlist|Size guide|Account settings|\
        Inicio|Buscar|Siguiente|Anterior|Ayuda|Contacto|Iniciar sesión|Ver más|Noticias|Precios|\
        Quiénes somos|Mi cuenta|Categorías|Idioma|Descargar|Añadir al carrito|Doña Juana|\
        Accueil|Rechercher|Suivant|Précédent|Aide|Se connecter|Voir plus|Actualités|Mon compte|\
        Télécharger|Paramètres|Langue|Panier|Les prix|Qui sommes-nous|\
        Startseite|Suchen|Weiter|Zurück|Hilfe|Kontakt|Einloggen|Mehr anzeigen|Nachrichten|Preise|\
        Über uns|Mein Konto|Herunterladen|Sprache|Warenkorb|Wir bieten mehr|Impressum|Datenschutz|\
        Início|Pesquisar|Próximo|Ajuda|Contato|Entrar|Ver mais|Notícias|Preços|Sobre nós|\
        Minha conta|Baixar|Configurações|Carrinho|\
        Cerca|Avanti|Indietro|Aiuto|Contatti|Accedi|Mostra altro|Notizie|Prezzi|Chi siamo|\
        Il mio account|Scarica|Impostazioni|Carrello|Opere pubbliche|\
        Zoeken|Volgende|Vorige|Hulp|Contact opnemen|Inloggen|Meer lezen|Nieuws|Prijzen|Over ons|\
        Mijn account|Downloaden|Instellingen|Winkelwagen|Nieuwe boeken|Wij bieden zorg|\
        Strona główna|Szukaj|Dalej|Wstecz|Pomoc|Zaloguj się|Więcej|Aktualności|Cennik|O nas|\
        Moje konto|Pobierz|Ustawienia|Koszyk|Zapisz|\
        Главная|Поиск|Далее|Назад|Помощь|Контакты|Войти|Показать ещё|Новости|Цены|О нас|\
        Мой аккаунт|Скачать|Язык|Корзина|\
        Головна|Пошук|Далі|Допомога|Увійти|Показати ще|Новини|Ціни|Про нас|Мій акаунт|Завантажити|\
        Налаштування|Кошик|\
        Ana sayfa|Ara|İleri|Geri|Yardım|İletişim|Giriş yap|Daha fazla|Haberler|Fiyatlar|Hakkımızda|\
        Hesabım|İndir|Ayarlar|Sepet|\
        Trang chủ|Tìm kiếm|Tiếp theo|Quay lại|Trợ giúp|Liên hệ|Đăng nhập|Xem thêm|Tin tức|Giá|\
        Về chúng tôi|Tài khoản của tôi|Tải xuống|Cài đặt|Giỏ hàng|Ngôn ngữ|\
        Beranda|Cari|Selanjutnya|Kembali|Bantuan|Kontak|Masuk|Lihat lainnya|Berita|Harga|\
        Tentang kami|Akun saya|Unduh|Pengaturan|Keranjang|Daftar isi|Terima kasih|\
        الرئيسية|بحث|التالي|السابق|مساعدة|اتصل بنا|تسجيل الدخول|المزيد|الأخبار|الأسعار|من نحن|\
        حسابي|تحميل|الإعدادات|السلة|حول الموقع|اللغة|\
        होम|खोजें|अगला|पिछला|मदद|संपर्क करें|लॉग इन|और देखें|समाचार|कीमत|हमारे बारे में|मेरा खाता|\
        डाउनलोड|सेटिंग|कार्ट|शेयर बाजार|उत्तर प्रदेश|\
        首页|搜索|下一页|上一页|帮助|联系我们|登录|查看更多|新闻|价格|关于我们|我的账户|下载|设置|\
        购物车|加入购物车|全部评论|首頁|搜尋|下一頁|說明|聯絡我們|登入|更多|新聞|價格|關於我們|我的帳戶|\
        下載|設定|購物車|\
        ホーム|検索|次へ|前へ|ヘルプ|お問い合わせ|ログイン|もっと見る|ニュース|料金|会社概要|\
        マイページ|ダウンロード|設定|カート|カートに入れる|コメント一覧|\
        홈|검색|다음|이전|도움말|문의하기|로그인|더보기|뉴스|가격|회사 소개|내 계정|다운로드|설정|\
        장바구니|게시판|댓글 12개|고객 지원|따뜻해지는 날씨";
}
