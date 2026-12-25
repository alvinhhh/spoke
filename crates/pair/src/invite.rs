//! One-time invitations, shown as a QR code by the desktop.

use crate::{
    Error, Result, net, opaque,
    tls::Key,
    wire::{Secret, b64},
};
use qrcode::{Color, EcLevel, QrCode};
use std::{net::SocketAddr, time::Duration};
use zeroize::Zeroizing;

/// Longest an invitation can stay open.
pub const MAX_INVITATION: Duration = Duration::from_secs(300);
const FORMAT: &str = "spoke-pair-1";
const MAX_CODE: usize = 256;

/// What a desktop shows and a phone scans. It works once.
///
/// It holds a secret. Show it on screen only, never log or save it, and read
/// it with the app's own scanner. A link that opens the app could be claimed
/// by another app.
pub struct Invitation {
    pub(crate) address: SocketAddr,
    pub(crate) desktop: Key,
    pub(crate) secret: Zeroizing<Secret>,
    pub(crate) expires_at: i64,
}
opaque!(Invitation);

impl Invitation {
    /// Read scanned text. Rejects anything but a Spoke code for a local address.
    pub fn parse(text: &str) -> Result<Self> {
        if text.len() > MAX_CODE {
            return Err(Error::TooLarge);
        }
        let mut parts = text.trim().split(',');
        let mut part = || parts.next().ok_or(Error::Invalid);
        if part()? != FORMAT {
            return Err(Error::Invalid);
        }
        let address = part()?.parse().map_err(|_| Error::Invalid)?;
        let desktop = b64::decode(part()?).ok_or(Error::Invalid)?;
        let secret = b64::decode(part()?).map(Zeroizing::new);
        let expires_at = part()?.parse().map_err(|_| Error::Invalid)?;
        if part().is_ok() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            address: net::local(address)?,
            desktop,
            secret: secret.ok_or(Error::Invalid)?,
            expires_at,
        })
    }

    /// The text inside the QR code. Treat it as a password.
    pub fn text(&self) -> Zeroizing<String> {
        let desktop = b64::encode(&self.desktop);
        let secret = b64::encode(&self.secret[..]);
        Zeroizing::new(format!(
            "{FORMAT},{},{},{},{}",
            self.address, *desktop, *secret, self.expires_at
        ))
    }

    /// The code to draw.
    pub fn qr(&self) -> Result<Qr> {
        let code = QrCode::with_error_correction_level(self.text().as_bytes(), EcLevel::M)
            .map_err(|_| Error::Internal)?;
        Ok(Qr {
            size: code.width(),
            dark: code
                .into_colors()
                .into_iter()
                .map(|color| color == Color::Dark)
                .collect(),
        })
    }

    /// Where the phone will connect.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// When the desktop stops accepting it, by the desktop's clock.
    pub fn expires_at(&self) -> i64 {
        self.expires_at
    }
}

/// A square QR code. Draw it dark on light with a light border of four modules.
pub struct Qr {
    size: usize,
    dark: Vec<bool>,
}
opaque!(Qr);

impl Qr {
    /// Modules along each side, without the border.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Whether a module is dark. Everything outside the code is light.
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.dark[y * self.size + x]
    }
}
