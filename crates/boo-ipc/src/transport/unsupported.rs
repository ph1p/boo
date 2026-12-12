//! Platforms with neither Unix sockets nor named pipes: nothing connects
//! and nothing binds.

use std::io;
use std::path::Path;
use std::time::Duration;

fn unsupported(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("Boo's control socket is not available on this platform ({})", path.display()),
    )
}

/// Never constructed.
pub enum Stream {}

impl Stream {
    pub fn connect(path: &Path) -> io::Result<Stream> {
        Err(unsupported(path))
    }

    pub fn set_read_timeout(&self, _timeout: Option<Duration>) -> io::Result<()> {
        match *self {}
    }

    pub fn set_write_timeout(&self, _timeout: Option<Duration>) -> io::Result<()> {
        match *self {}
    }

    pub fn try_clone(&self) -> io::Result<Stream> {
        match *self {}
    }

    pub fn shutdown(&self) -> io::Result<()> {
        match *self {}
    }

    pub fn read(&self, _buf: &mut [u8]) -> io::Result<usize> {
        match *self {}
    }

    pub fn write(&self, _buf: &[u8]) -> io::Result<usize> {
        match *self {}
    }

    pub fn write_all_within(&self, _data: &[u8], _budget: Duration) -> bool {
        match *self {}
    }

    pub fn peer_is_same_user(&self) -> bool {
        match *self {}
    }
}

/// Never constructed.
pub enum Listener {}

impl Listener {
    pub fn bind(path: &Path) -> io::Result<Listener> {
        Err(unsupported(path))
    }

    pub fn accept(&self) -> io::Result<Option<Stream>> {
        match *self {}
    }

    pub fn stop(&self) {
        match *self {}
    }

    pub fn remove_endpoint(&self) {
        match *self {}
    }
}
