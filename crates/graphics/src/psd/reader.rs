//! ビッグエンディアンの値を、先頭から順に読む。

use std::io;

use super::descriptor::decode;
use crate::load::invalid;

#[derive(Clone, Copy)]
pub struct Reader<'a> {
    rest: &'a [u8],
    /// 読み終えたところの、ファイルの中での場所。
    place: usize,
}

fn ended() -> io::Error {
    invalid("PSD が途中で終わっています")
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            rest: bytes,
            place: 0,
        }
    }

    pub fn rest(&self) -> &'a [u8] {
        self.rest
    }

    pub fn place(&self) -> usize {
        self.place
    }

    pub fn take(&mut self, length: usize) -> io::Result<&'a [u8]> {
        let (taken, rest) = self.rest.split_at_checked(length).ok_or_else(ended)?;
        self.rest = rest;
        self.place += length;
        Ok(taken)
    }

    /// 決まった長さの区画を、別に読めるようにする。
    pub fn section(&mut self, length: usize) -> io::Result<Self> {
        let place = self.place;
        self.take(length).map(|rest| Self { rest, place })
    }

    pub fn array<const LENGTH: usize>(&mut self) -> io::Result<[u8; LENGTH]> {
        let taken = self.take(LENGTH)?;
        Ok(*taken.first_chunk().expect("長さは確かめてある"))
    }

    pub fn byte(&mut self) -> io::Result<u8> {
        self.array().map(|[byte]| byte)
    }

    pub fn short(&mut self) -> io::Result<u16> {
        self.array().map(u16::from_be_bytes)
    }

    pub fn long(&mut self) -> io::Result<u32> {
        self.array().map(u32::from_be_bytes)
    }

    pub fn int(&mut self) -> io::Result<i32> {
        self.array().map(i32::from_be_bytes)
    }

    pub fn double(&mut self) -> io::Result<f64> {
        self.array().map(f64::from_be_bytes)
    }

    /// 長さ。大きな形式 (PSB) では 8 バイトになるものがある。
    pub fn length(&mut self, is_wide: bool) -> io::Result<usize> {
        let length = if is_wide {
            u64::from_be_bytes(self.array()?)
        } else {
            self.long()?.into()
        };
        usize::try_from(length).map_err(invalid)
    }

    /// 文字数に続く UTF-16 の文字列。
    pub fn units(&mut self) -> io::Result<Vec<u16>> {
        let count = self.long()? as usize;
        let bytes = self.take(count.checked_mul(2).ok_or_else(ended)?)?;
        Ok(bytes
            .as_chunks()
            .0
            .iter()
            .copied()
            .map(u16::from_be_bytes)
            .collect())
    }

    /// 終わりの 0 を除いた文字列。
    pub fn text(&mut self) -> io::Result<String> {
        self.units().map(|units| decode(&units))
    }

    /// 長さに続く文字列。全体の長さを `unit` の倍数にそろえてある。
    pub fn short_text(&mut self, unit: usize) -> io::Result<&'a [u8]> {
        let length = usize::from(self.byte()?);
        let text = self.take(length)?;
        let padding = (length + 1).next_multiple_of(unit) - (length + 1);
        self.take(padding)?;
        Ok(text)
    }
}
