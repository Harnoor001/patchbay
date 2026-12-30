//! Telnet: a terminal over a bare connection. Nothing is encrypted and nobody proves who they are,
//! so it is only for equipment that has nothing better.

use std::sync::Arc;

use bytes::Bytes;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::reach::Stream;
use super::shell::{Controls, End, Input};
use super::Sink;
use crate::error::Result;

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const BREAK: u8 = 243;
const SE: u8 = 240;

const BINARY: u8 = 0;
const ECHO: u8 = 1;
const GO_AHEAD: u8 = 3;
const TERMINAL: u8 = 24;
const SIZE: u8 = 31;
const ENVIRONMENT: u8 = 39;

/// No answer the other side may ask for is longer than this.
const MAX_QUESTION: usize = 1024;

#[derive(Default)]
enum At {
    #[default]
    Text,
    /// After a carriage return, which may be followed by a zero that means nothing.
    Return,
    Command,
    Option(u8),
    Question,
    QuestionCommand,
}

pub struct Telnet {
    term: String,
    user: String,
    size: (u32, u32),
    at: At,
    question: Vec<u8>,
    /// What this side does, and what the other side does.
    ours: [bool; 256],
    theirs: [bool; 256],
    /// The line being typed, when the other side leaves that to us.
    line: String,
}

impl Telnet {
    pub fn new(term: &str, user: &str, size: (u32, u32)) -> Self {
        Self { term: term.into(), user: user.into(), size, at: At::Text, question: vec![], ours: [false; 256], theirs: [false; 256], line: String::new() }
    }

    fn can(&self, option: u8) -> bool {
        matches!(option, BINARY | GO_AHEAD | TERMINAL | SIZE) || (option == ENVIRONMENT && !self.user.is_empty())
    }

    /// Takes what came from the other side. Text goes to `show`, answers to `send`.
    pub fn receive(&mut self, bytes: &[u8], show: &mut Vec<u8>, send: &mut Vec<u8>) {
        for &b in bytes {
            self.at = match std::mem::take(&mut self.at) {
                At::Return if b == 0 => At::Text,
                At::Text | At::Return => match b {
                    IAC => At::Command,
                    _ => {
                        show.push(b);
                        if b == b'\r' && !self.theirs[BINARY as usize] { At::Return } else { At::Text }
                    }
                },
                At::Command => match b {
                    IAC => {
                        show.push(IAC);
                        At::Text
                    }
                    WILL | WONT | DO | DONT => At::Option(b),
                    SB => {
                        self.question.clear();
                        At::Question
                    }
                    _ => At::Text,
                },
                At::Option(verb) => {
                    self.agree(verb, b, send);
                    At::Text
                }
                At::Question => {
                    if b == IAC {
                        At::QuestionCommand
                    } else {
                        if self.question.len() < MAX_QUESTION {
                            self.question.push(b);
                        }
                        At::Question
                    }
                }
                At::QuestionCommand => match b {
                    SE => {
                        self.answer(send);
                        At::Text
                    }
                    _ => {
                        if b == IAC && self.question.len() < MAX_QUESTION {
                            self.question.push(b);
                        }
                        At::Question
                    }
                },
            };
        }
    }

    /// Only a change is answered, so that two polite sides cannot go on for ever.
    fn agree(&mut self, verb: u8, option: u8, send: &mut Vec<u8>) {
        let i = option as usize;
        let (yes, no, able, now) = match verb {
            DO | DONT => (WILL, WONT, self.can(option), &mut self.ours[i]),
            _ => (DO, DONT, matches!(option, BINARY | ECHO | GO_AHEAD), &mut self.theirs[i]),
        };
        let asked = matches!(verb, DO | WILL);
        if asked && !able {
            send.extend([IAC, no, option]);
        } else if asked != *now {
            *now = asked;
            send.extend([IAC, if asked { yes } else { no }, option]);
            if verb == DO && option == SIZE {
                self.tell_size(send);
            }
        }
    }

    fn answer(&mut self, send: &mut Vec<u8>) {
        const IS: u8 = 0;
        const ASK: u8 = 1;
        let [option, ASK, ..] = self.question[..] else { return };
        if !self.ours[option as usize] {
            return;
        }
        let text: Vec<u8> = match option {
            TERMINAL => self.term.to_uppercase().into_bytes(),
            // The name to sign in with, and nothing else about this computer.
            ENVIRONMENT => [&[0][..], b"USER", &[1], self.user.as_bytes()].concat(),
            _ => return,
        };
        send.extend([IAC, SB, option, IS]);
        send.extend(text);
        send.extend([IAC, SE]);
    }

    fn tell_size(&self, send: &mut Vec<u8>) {
        send.extend([IAC, SB, SIZE]);
        for n in [self.size.0, self.size.1] {
            for b in (n.min(65535) as u16).to_be_bytes() {
                send.push(b);
                if b == IAC {
                    send.push(IAC);
                }
            }
        }
        send.extend([IAC, SE]);
    }

    pub fn resize(&mut self, size: (u32, u32), send: &mut Vec<u8>) {
        if size != self.size {
            self.size = size;
            if self.ours[SIZE as usize] {
                self.tell_size(send);
            }
        }
    }

    /// Takes what was typed. When the other side does not echo, the line is kept, shown and
    /// corrected here until Return. A `secret` one is never shown.
    pub fn typed(&mut self, bytes: &[u8], secret: bool, show: &mut Vec<u8>, send: &mut Vec<u8>) {
        if self.theirs[ECHO as usize] || self.ours[BINARY as usize] {
            for &b in bytes {
                match b {
                    IAC => send.extend([IAC, IAC]),
                    b'\r' if !self.ours[BINARY as usize] => send.extend([b'\r', 0]),
                    _ => send.push(b),
                }
            }
            return;
        }
        for c in String::from_utf8_lossy(bytes).chars() {
            match c {
                '\r' | '\n' => {
                    send.extend(self.line.drain(..).collect::<String>().bytes());
                    send.extend(b"\r\n");
                    show.extend(b"\r\n");
                }
                '\u{7f}' | '\u{8}' => {
                    if self.line.pop().is_some() {
                        show.extend(b"\x08 \x08");
                    }
                }
                c if c.is_control() => send.push(c as u8),
                c => {
                    self.line.push(c);
                    if !secret {
                        show.extend(c.encode_utf8(&mut [0; 4]).bytes());
                    }
                }
            }
        }
    }
}

pub async fn run(stream: Stream, mut t: Telnet, controls: &Arc<Controls>, mut input: mpsc::Receiver<Input>, sink: &Arc<dyn Sink>, ready: impl FnOnce()) -> Result<End> {
    let (mut from, mut to) = tokio::io::split(stream);
    ready();
    let show = |text: Vec<u8>| {
        if !text.is_empty() {
            controls.backlog.add(text.len());
            sink.data(Bytes::from(text));
        }
    };
    let mut buf = vec![0; 16 * 1024];
    let mut typing = true;
    loop {
        let (mut text, mut send) = (vec![], vec![]);
        tokio::select! {
            () = controls.cancel.cancelled() => return Ok(End::ByUser),
            i = input.recv(), if typing => match i {
                Some(Input::Data(b)) => t.typed(&b, false, &mut text, &mut send),
                Some(Input::Secret(b)) => t.typed(&b, true, &mut text, &mut send),
                Some(Input::Break) => send.extend([IAC, BREAK]),
                Some(Input::Resize) => t.resize(*controls.size.lock().unwrap(), &mut send),
                None => typing = false,
            },
            n = async {
                controls.backlog.wait_for_room().await;
                from.read(&mut buf).await
            } => match n {
                Ok(0) => return Ok(End::Exited(None)),
                Ok(n) => t.receive(&buf[..n], &mut text, &mut send),
                Err(e) => return Ok(End::Lost(format!("The connection was lost: {e}."))),
            },
        }
        show(text);
        if !send.is_empty() {
            tokio::select! {
                () = controls.cancel.cancelled() => return Ok(End::ByUser),
                r = async { to.write_all(&send).await?; to.flush().await } => if let Err(e) = r {
                    return Ok(End::Lost(format!("The connection was lost: {e}.")));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hear(t: &mut Telnet, b: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut show, mut send) = (vec![], vec![]);
        t.receive(b, &mut show, &mut send);
        (show, send)
    }

    fn say(t: &mut Telnet, b: &str, secret: bool) -> (String, Vec<u8>) {
        let (mut show, mut send) = (vec![], vec![]);
        t.typed(b.as_bytes(), secret, &mut show, &mut send);
        (String::from_utf8(show).unwrap(), send)
    }

    #[test]
    fn agrees_to_what_it_knows_and_nothing_else() {
        let mut t = Telnet::new("xterm-256color", "", (255, 24));
        // A size of 255 holds the byte that starts a command, so it is doubled.
        assert_eq!(hear(&mut t, &[IAC, DO, SIZE]).1, [IAC, WILL, SIZE, IAC, SB, SIZE, 0, 255, 255, 0, 24, IAC, SE]);
        assert!(hear(&mut t, &[IAC, DO, SIZE]).1.is_empty(), "already agreed");
        assert_eq!(hear(&mut t, &[IAC, DO, ENVIRONMENT, IAC, WILL, 200]).1, [IAC, WONT, ENVIRONMENT, IAC, DONT, 200]);
        assert!(hear(&mut t, &[IAC, SB, TERMINAL, 1, IAC, SE]).1.is_empty(), "not agreed yet");
        assert_eq!(hear(&mut t, &[IAC, DO, TERMINAL, IAC, SB, TERMINAL, 1, IAC, SE]).1, [&[IAC, WILL, TERMINAL, IAC, SB, TERMINAL, 0][..], b"XTERM-256COLOR", &[IAC, SE]].concat());
        let mut t = Telnet::new("vt100", "ada", (80, 24));
        assert_eq!(hear(&mut t, &[IAC, DO, ENVIRONMENT, IAC, SB, ENVIRONMENT, 1, IAC, SE]).1[3..], [&[IAC, SB, ENVIRONMENT, 0, 0][..], b"USER\x01ada", &[IAC, SE]].concat());
    }

    #[test]
    fn text_survives_being_cut_anywhere() {
        let all = [&b"one\r\0two"[..], &[IAC, IAC, IAC, WILL, ECHO], b"\r\nthree", &[IAC, SB, 99, 1, IAC, IAC, IAC, SE], b"!"].concat();
        for cut in 0..all.len() {
            let mut t = Telnet::new("vt100", "", (80, 24));
            let (mut a, b) = (hear(&mut t, &all[..cut]).0, hear(&mut t, &all[cut..]).0);
            a.extend(b);
            assert_eq!(a, [&b"one\rtwo"[..], &[255], b"\r\nthree!"].concat(), "cut at {cut}");
        }
    }

    #[test]
    fn a_line_is_edited_here_until_the_other_side_echoes() {
        let mut t = Telnet::new("vt100", "", (80, 24));
        assert_eq!(say(&mut t, "héx\u{7f}\r", false), ("héx\u{8} \u{8}\r\n".into(), "hé\r\n".into()));
        assert_eq!(say(&mut t, "\u{7f}\u{3}", false), (String::new(), vec![3]));
        assert_eq!(say(&mut t, "hidden\r", true), ("\r\n".into(), b"hidden\r\n".to_vec()));
        hear(&mut t, &[IAC, WILL, ECHO]);
        assert_eq!(say(&mut t, "ab\r", false), (String::new(), b"ab\r\0".to_vec()));
    }
}
