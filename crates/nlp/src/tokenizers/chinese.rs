/*
 * SPDX-FileCopyrightText: 2020 Stalwart Labs LLC <hello@stalw.art>
 *
 * SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-SEL
 */

use std::{
    borrow::Cow,
    io::BufReader,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
    vec::IntoIter,
};

use jieba_rs::Jieba;

use super::{InnerToken, Token};

/// The loaded dictionary takes around 30 MB, so it is dropped after this long without use.
const JIEBA_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

static JIEBA_DICT: &[u8] = include_bytes!("../../resources/jieba/dict.txt.zst");

static JIEBA: Mutex<JiebaCache> = Mutex::new(JiebaCache {
    jieba: None,
    last_used: None,
});

struct JiebaCache {
    jieba: Option<Arc<Jieba>>,
    last_used: Option<Instant>,
}

/// Returns the shared segmenter, loading the dictionary on first use. A background
/// thread drops it again once it has gone unused for `JIEBA_IDLE_TIMEOUT`.
pub(crate) fn jieba() -> Arc<Jieba> {
    let mut cache = JIEBA.lock().unwrap_or_else(|err| err.into_inner());
    cache.last_used = Some(Instant::now());
    if let Some(jieba) = &cache.jieba {
        return jieba.clone();
    }

    let jieba = Arc::new(
        zstd::stream::read::Decoder::with_buffer(JIEBA_DICT)
            .and_then(|dict| {
                Jieba::with_dict(&mut BufReader::new(dict)).map_err(std::io::Error::other)
            })
            .expect("embedded Jieba dictionary is valid"),
    );
    cache.jieba = Some(jieba.clone());
    let _ = std::thread::Builder::new()
        .name("jieba-unload".into())
        .spawn(unload_when_idle);
    jieba
}

fn unload_when_idle() {
    loop {
        let wait = {
            let mut cache = JIEBA.lock().unwrap_or_else(|err| err.into_inner());
            let idle = cache.last_used.map_or(JIEBA_IDLE_TIMEOUT, |used| used.elapsed());
            if idle >= JIEBA_IDLE_TIMEOUT {
                let jieba = cache.jieba.take();
                drop(cache);
                drop(jieba);
                return;
            }
            JIEBA_IDLE_TIMEOUT - idle
        };
        std::thread::sleep(wait);
    }
}

pub struct ChineseTokenizer<'x, T, I>
where
    T: Iterator<Item = Token<I>>,
    I: InnerToken<'x>,
{
    tokenizer: T,
    tokens: IntoIter<Token<I>>,
    phantom: std::marker::PhantomData<&'x str>,
}

impl<'x, T, I> ChineseTokenizer<'x, T, I>
where
    T: Iterator<Item = Token<I>>,
    I: InnerToken<'x>,
{
    pub fn new(tokenizer: T) -> Self {
        ChineseTokenizer {
            tokenizer,
            tokens: Vec::new().into_iter(),
            phantom: std::marker::PhantomData,
        }
    }
}

impl<'x, T, I> Iterator for ChineseTokenizer<'x, T, I>
where
    T: Iterator<Item = Token<I>>,
    I: InnerToken<'x>,
{
    type Item = Token<I>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(token) = self.tokens.next() {
                return Some(token);
            } else {
                let token = self.tokenizer.next()?;
                if token.word.is_alphabetic_8bit() {
                    let mut token_to = token.from;
                    let jieba = jieba();
                    match token.word.unwrap_alphabetic() {
                        Cow::Borrowed(word) => {
                            self.tokens = jieba
                                .cut(word, false)
                                .into_iter()
                                .map(|cut| {
                                    let token_from = token_to;
                                    token_to += cut.word.len();
                                    Token {
                                        word: I::new_alphabetic(cut.word),
                                        from: token_from,
                                        to: token_to,
                                    }
                                })
                                .collect::<Vec<_>>()
                                .into_iter();
                        }
                        Cow::Owned(word) => {
                            self.tokens = jieba
                                .cut(&word, false)
                                .into_iter()
                                .map(|cut| {
                                    let token_from = token_to;
                                    token_to += cut.word.len();
                                    Token {
                                        word: I::new_alphabetic(cut.word.to_string()),
                                        from: token_from,
                                        to: token_to,
                                    }
                                })
                                .collect::<Vec<_>>()
                                .into_iter();
                        }
                    }
                } else {
                    return token.into();
                }
            }
        }
    }
}

#[cfg(all(test, stalwart_tests))]
#[rustfmt::skip]
#[path = "../../../../../stalwart-tests/unit/nlp/src/tokenizers/chinese/tests.rs"]
mod tests;
