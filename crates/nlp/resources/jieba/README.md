`dict.txt.zst` is the default dictionary of [jieba-rs](https://github.com/messense/jieba-rs) 0.11
(`src/data/dict.txt`, MIT license), compressed with `zstd -19 --long=23`.

It is shipped here instead of using the crate's `default-dict` feature, which keeps the inflated
dictionary text in a `static` for the life of the process. Loading it from this file lets the
tokenizer drop the whole dictionary when it is not in use.
