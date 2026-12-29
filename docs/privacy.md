# Native privacy in Blitz

Blitz keeps Servo. [CloakBrowser](https://github.com/CloakHQ/CloakBrowser) wraps a custom
Chromium binary; its C++ fingerprint modifications cannot be loaded into Servo. The relevant
design principle is to apply policy at the engine/network boundary so it is consistent, rather
than patching JavaScript globals in each page.

This implementation applies that principle in three places:

| Control | Behavior |
| --- | --- |
| Network filtering | EasyList and EasyPrivacy cancel matching HTTP(S) resources through Servo's delegates. See [adblock.md](adblock.md). |
| Reduced device exposure | Native Servo preferences disable gamepad, WebXR, Bluetooth, WebRTC (including transceivers), and geolocation APIs. These capabilities stay consistent for the engine's lifetime. Some were already off in Servo; Blitz explicitly keeps them off under this policy. |
| Navigation URL cleanup | Browser-initiated navigations remove known campaign/click parameters before requesting the page and recording the cleaned URL in history. Other query bytes, duplicate parameters, ordering, and fragments are preserved. |

These defaults apply to older profiles as well. In the profile's `config.toml`:

```toml
[privacy]
reduce_device_exposure = true
strip_tracking_parameters = true
```

Restart Blitz after editing. Setting `reduce_device_exposure = false` restores Servo's native
defaults, which may still leave some APIs unavailable. Set it to false for sites that need
gamepads or XR. Setting `strip_tracking_parameters = false` keeps navigation URLs unchanged.
Ad/tracker blocking has its own pause switch in the shield panel.

URL cleanup removes `utm_source`, `utm_medium`, `utm_campaign`, `utm_term`, `utm_content`,
`utm_id`, `fbclid`, `gclid`, `dclid`, `msclkid`, `mc_cid`, and `mc_eid`. Names are decoded and
matched case-insensitively. URLs containing `signature`, `sig`, `X-Amz-Signature`, or
`X-Goog-Signature` are left intact. This is a conservative safeguard, not recognition of every
signing format; disable cleanup if a site requires the full URL. In-page navigations, redirects,
subresources, and POST requests are not rewritten by this pass.

## Scope of fingerprint protection

This is an initial native privacy layer, not CloakBrowser-equivalent fingerprint protection.
It does not randomize canvas/audio output, mask GPU/font fingerprints, reduce timer precision,
change TLS fingerprints, supply GPC headers, or guarantee passage through bot checks. The existing
Firefox-compatible User-Agent used for Servo layout compatibility is preserved. No JavaScript
spoofing, remote automation service, or Chromium binary is introduced.

Full fingerprint resistance requires maintained Servo/SpiderMonkey source patches and browser
tests that cover windows, iframes, workers, and repeated profile launches. A next engine patch
should define one coherent policy for canvas readback, WebGL capabilities, audio readback, font
enumeration, CPU reporting, screen metrics, and timers. Per-profile state must be explicit and
stable; independently randomizing each API creates inconsistencies that identify the browser.

## Verification

Unit tests cover preference defaults/opt-out, old-profile migration, query-byte preservation,
signed-link exclusions, rule types, pause behavior, and counter refreshes. The explicit live
Servo test described in [adblock.md](adblock.md) checks cancellation against a local server.
