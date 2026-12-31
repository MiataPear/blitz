# servo-default-resources 0.9.0, patched for Blitz

A copy of [`servo-default-resources` 0.9.0](https://crates.io/crates/servo-default-resources/0.9.0)
(MPL-2.0) with two changed files.

**`resources/neterror.html`** is what a page that can't load shows. The original is one line of plain
text. This one looks like the rest of Blitz, says what went wrong in plain words and can try again.

**`resources/badcert.html`** is what a site with a certificate that can't be trusted shows. The original
has a button that accepts the certificate, and holds the secret that makes Servo accept it. This one has
neither, so there is no way past the warning.

Servo puts the reason into the first page as it is, without escaping it. In 0.9.0 every reason is a fixed
phrase of Servo or an error number. Check that again (`NetworkError` in `servo-net-traits`) before moving
to a new version: a reason that a site can choose would let it run scripts there.

A site that redirects without end still shows an empty page: Servo stops after 20 redirects but does not load
its error page.

To move to a new Servo version, copy the published crate over this folder and put these two files back.
