//! The encrypted connection between a page and SLV.
//!
//! The link that opens the page has a random key in it. With that key, both sides make a temporary
//! pair of keys, send each other the public half, and calculate the keys for everything that
//! follows. This is `NNpsk0` of the Noise protocol: <https://noiseprotocol.org/noise.html>. So the
//! link alone opens nothing, neither a recorded connection nor one that somebody listens to.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use snow::{Builder, HandshakeState, TransportState};

const PROTOCOL: &str = "Noise_NNpsk0_25519_AESGCM_SHA256";
/// Both sides have to mean the same thing by the messages that they exchange.
const PURPOSE: &[u8] = b"slv web 1";
const KEY_SIZE: usize = 32;
/// The largest message of the protocol, and how much of it encryption takes.
pub const MAX_FRAME: usize = 65_535;
const TAG: usize = 16;
/// Each part begins with one of these.
const LAST: u8 = 1;
const MORE: u8 = 0;
const MAX_PART: usize = MAX_FRAME - TAG - 1;
/// Somebody may import a file, but not a film.
const MAX_MESSAGE: usize = 24 * 1024 * 1024;

/// The key in a link.
pub struct LinkKey([u8; KEY_SIZE]);

impl LinkKey {
    pub fn new() -> Self {
        let mut key = [0; KEY_SIZE];
        getrandom::fill(&mut key).expect("the system has random numbers");
        Self(key)
    }

    pub fn to_text(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }
}

/// A message that wasn't made with the right key, or that isn't the next one.
#[derive(Debug, PartialEq, Eq)]
pub struct Unreadable;

impl From<snow::Error> for Unreadable {
    fn from(_: snow::Error) -> Self {
        Self
    }
}

pub struct Channel {
    keys: TransportState,
    /// The parts of a message that isn't complete yet.
    received: Vec<u8>,
}

/// A page that knew the key of the link.
pub struct Accepted {
    pub channel: Channel,
    /// What the page needs to calculate the same keys.
    pub answer: Vec<u8>,
    pub session_id: String,
}

fn handshake(key: &LinkKey, is_page: bool) -> HandshakeState {
    let builder = Builder::new(PROTOCOL.parse().expect("a valid protocol"));
    let builder = builder.psk(0, &key.0).and_then(|b| b.prologue(PURPOSE));
    let state = builder.and_then(|builder| match is_page {
        true => builder.build_initiator(),
        false => builder.build_responder(),
    });
    state.expect("a complete handshake")
}

/// Eight characters of the hash over everything that the two sides have used to make their keys. If
/// both show the same, nobody is in between. None of the characters looks like another one.
fn session_id(state: &HandshakeState) -> String {
    const CHARACTERS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let hash = state.get_handshake_hash();
    let mut number = u64::from_be_bytes(hash[..8].try_into().expect("a long hash"));
    let mut id = String::new();
    for position in 0..8 {
        if position == 4 {
            id.push('-');
        }
        let count = CHARACTERS.len() as u64;
        id.push(char::from(CHARACTERS[(number % count) as usize]));
        number /= count;
    }
    id
}

impl Channel {
    /// Reads the first message of a page and prepares the answer to it.
    pub fn accept(key: &LinkKey, first: &[u8], greeting: &[u8]) -> Result<Accepted, Unreadable> {
        let mut state = handshake(key, false);
        let mut buffer = vec![0; MAX_FRAME];
        state.read_message(first, &mut buffer)?;
        let size = state.write_message(greeting, &mut buffer)?;
        Ok(Accepted {
            answer: buffer[..size].to_vec(),
            session_id: session_id(&state),
            channel: Self::new(state)?,
        })
    }

    fn new(state: HandshakeState) -> Result<Self, Unreadable> {
        Ok(Self {
            keys: state.into_transport_mode()?,
            received: Vec::new(),
        })
    }

    /// Encrypts a message. The parts have to be sent in this order, and before the next message.
    pub fn seal(&mut self, message: &[u8]) -> Vec<Vec<u8>> {
        let count = message.len().div_ceil(MAX_PART).max(1);
        let mut frames = Vec::with_capacity(count);
        for index in 0..count {
            let part = &message[index * MAX_PART..message.len().min((index + 1) * MAX_PART)];
            let mark = if index + 1 == count { LAST } else { MORE };
            let plain = [&[mark], part].concat();
            let mut frame = vec![0; plain.len() + TAG];
            let size = self.keys.write_message(&plain, &mut frame);
            frame.truncate(size.expect("a message of the right size"));
            frames.push(frame);
        }
        frames
    }

    /// Decrypts a part, and returns the message if this was its last one. A part that was changed,
    /// repeated or left out is an error, and nothing can be read any more after that.
    pub fn open(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>, Unreadable> {
        let mut plain = vec![0; frame.len()];
        let size = self.keys.read_message(frame, &mut plain)?;
        let (mark, part) = plain[..size].split_first().ok_or(Unreadable)?;
        if self.received.len() + part.len() > MAX_MESSAGE {
            return Err(Unreadable);
        }
        self.received.extend_from_slice(part);
        match *mark {
            LAST => Ok(Some(std::mem::take(&mut self.received))),
            MORE => Ok(None),
            _ => Err(Unreadable),
        }
    }
}

/// The other side, for tests.
#[cfg(test)]
pub mod page {
    use super::*;

    pub struct Page {
        state: HandshakeState,
    }

    impl Page {
        pub fn new(key: &str) -> Self {
            let key = URL_SAFE_NO_PAD.decode(key).unwrap();
            let state = handshake(&LinkKey(key.try_into().unwrap()), true);
            Self { state }
        }

        pub fn first(&mut self) -> Vec<u8> {
            let mut buffer = vec![0; MAX_FRAME];
            let size = self.state.write_message(&[], &mut buffer);
            buffer.truncate(size.unwrap());
            buffer
        }

        /// The channel, what SLV says about itself, and the ID of the session.
        pub fn finish(mut self, answer: &[u8]) -> Result<(Channel, Vec<u8>, String), Unreadable> {
            let mut buffer = vec![0; MAX_FRAME];
            let size = self.state.read_message(answer, &mut buffer)?;
            let id = session_id(&self.state);
            Ok((Channel::new(self.state)?, buffer[..size].to_vec(), id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::page::Page;
    use super::*;

    fn connect() -> (Channel, Channel) {
        let key = LinkKey::new();
        let mut page = Page::new(&key.to_text());
        let accepted = Channel::accept(&key, &page.first(), b"slv").unwrap();
        let (channel, greeting, id) = page.finish(&accepted.answer).unwrap();
        assert_eq!((&greeting[..], id), (&b"slv"[..], accepted.session_id));
        (channel, accepted.channel)
    }

    #[test]
    fn messages_of_every_size_arrive_in_both_directions() {
        let (mut page, mut slv) = connect();
        for size in [
            0,
            1,
            MAX_PART - 1,
            MAX_PART,
            MAX_PART + 1,
            3 * MAX_PART,
            500_000,
        ] {
            let message: Vec<u8> = (0..size).map(|index| (index % 251) as u8).collect();
            for _ in 0..2 {
                let frames = page.seal(&message);
                assert!(frames.iter().all(|frame| frame.len() <= MAX_FRAME));
                let mut arrived: Vec<_> = frames.iter().map(|f| slv.open(f).unwrap()).collect();
                assert_eq!(arrived.pop().unwrap(), Some(message.clone()));
                assert!(arrived.iter().all(Option::is_none));
                std::mem::swap(&mut page, &mut slv);
            }
        }
    }

    #[test]
    fn nothing_can_be_repeated_left_out_or_changed() {
        let changes: [fn(&mut Vec<Vec<u8>>); 5] = [
            |frames| frames[1] = frames[0].clone(),
            |frames| drop(frames.remove(0)),
            |frames| frames.swap(0, 1),
            |frames| frames[0][5] ^= 1,
            |frames| frames[0].truncate(5),
        ];
        for change in changes {
            let (mut page, mut slv) = connect();
            let mut frames = [&b"one"[..], b"two", b"three"]
                .map(|text| page.seal(text))
                .concat();
            change(&mut frames);
            let read = frames.iter().map(|frame| slv.open(frame));
            assert!(read.into_iter().any(|result| result == Err(Unreadable)));
        }
        // Not even back to where it comes from.
        let (mut page, _) = connect();
        let frame = page.seal(b"one").remove(0);
        assert_eq!(page.open(&frame), Err(Unreadable));
    }

    #[test]
    fn the_link_alone_opens_nothing() {
        let key = LinkKey::new();
        let mut page = Page::new(&key.to_text());
        let first = page.first();
        assert!(Channel::accept(&LinkKey::new(), &first, b"slv").is_err());
        let accepted = Channel::accept(&key, &first, b"slv").unwrap();
        // Somebody who has the link and has seen the first message still can't read the answer.
        let mut other = Page::new(&key.to_text());
        other.first();
        assert!(other.finish(&accepted.answer).is_err());
        // Whoever sits in between makes two connections, and those have different IDs.
        let mut page = Page::new(&key.to_text());
        let to_page = Channel::accept(&key, &page.first(), b"slv").unwrap();
        let mut between = Page::new(&key.to_text());
        let to_slv = Channel::accept(&key, &between.first(), b"slv").unwrap();
        let (_, _, shown_in_page) = page.finish(&to_page.answer).unwrap();
        assert_ne!(shown_in_page, to_slv.session_id);
    }

    #[test]
    fn a_message_has_a_limit() {
        let (mut page, mut slv) = connect();
        let frames = page.seal(&vec![0; MAX_MESSAGE + 1]);
        let mut read: Vec<_> = frames.iter().map(|frame| slv.open(frame)).collect();
        assert_eq!(read.pop(), Some(Err(Unreadable)));
        assert!(read.iter().all(|part| *part == Ok(None)));
    }

    #[test]
    fn session_ids_are_easy_to_compare() {
        let key = LinkKey::new();
        let ids: std::collections::BTreeSet<String> = (0..50)
            .map(|_| {
                let first = Page::new(&key.to_text()).first();
                Channel::accept(&key, &first, b"").unwrap().session_id
            })
            .collect();
        assert_eq!(ids.len(), 50);
        for id in ids {
            assert!(id.len() == 9 && id.as_bytes()[4] == b'-', "{id}");
            assert!(!id.contains(['0', '1', 'I', 'L', 'O']), "{id}");
        }
    }
}
