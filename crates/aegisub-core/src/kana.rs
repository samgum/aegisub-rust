//! Japanese kana<->romaji tables and karaoke syllable auto-matching.
//!
//! Faithful port of `libaegisub/common/kana_table.cpp` and `libaegisub/common/karaoke_matcher.cpp`.

use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

use crate::karaoke::KaraokeSyllable;
use crate::text_util::is_unicode_whitespace;

/// A kana <-> romaji mapping entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KanaPair {
    pub kana: &'static str,
    pub romaji: &'static str,
}

/// Complete kana-to-romaji table (sorted by `kana` UTF-8 bytes, matching upstream `kana_table.cpp`).
const KANA_TO_ROMAJI: &[KanaPair] = &[
    KanaPair { kana: "ぁ", romaji: "a" },
    KanaPair { kana: "あ", romaji: "a" },
    KanaPair { kana: "ぃ", romaji: "i" },
    KanaPair { kana: "い", romaji: "i" },
    KanaPair { kana: "ぅ", romaji: "u" },
    KanaPair { kana: "う", romaji: "u" },
    KanaPair { kana: "ぇ", romaji: "e" },
    KanaPair { kana: "え", romaji: "e" },
    KanaPair { kana: "ぉ", romaji: "o" },
    KanaPair { kana: "お", romaji: "o" },
    KanaPair { kana: "か", romaji: "ka" },
    KanaPair { kana: "が", romaji: "ga" },
    KanaPair { kana: "き", romaji: "ki" },
    KanaPair { kana: "きゃ", romaji: "kya" },
    KanaPair { kana: "きゅ", romaji: "kyu" },
    KanaPair { kana: "きょ", romaji: "kyo" },
    KanaPair { kana: "ぎ", romaji: "gi" },
    KanaPair { kana: "ぎゃ", romaji: "gya" },
    KanaPair { kana: "ぎゅ", romaji: "gyu" },
    KanaPair { kana: "ぎょ", romaji: "gyo" },
    KanaPair { kana: "く", romaji: "ku" },
    KanaPair { kana: "ぐ", romaji: "gu" },
    KanaPair { kana: "け", romaji: "ke" },
    KanaPair { kana: "げ", romaji: "ge" },
    KanaPair { kana: "こ", romaji: "ko" },
    KanaPair { kana: "ご", romaji: "go" },
    KanaPair { kana: "さ", romaji: "sa" },
    KanaPair { kana: "ざ", romaji: "za" },
    KanaPair { kana: "し", romaji: "shi" },
    KanaPair { kana: "しゃ", romaji: "sha" },
    KanaPair { kana: "しゅ", romaji: "shu" },
    KanaPair { kana: "しょ", romaji: "sho" },
    KanaPair { kana: "じ", romaji: "ji" },
    KanaPair { kana: "じゃ", romaji: "ja" },
    KanaPair { kana: "じゅ", romaji: "ju" },
    KanaPair { kana: "じょ", romaji: "jo" },
    KanaPair { kana: "す", romaji: "su" },
    KanaPair { kana: "ず", romaji: "zu" },
    KanaPair { kana: "せ", romaji: "se" },
    KanaPair { kana: "ぜ", romaji: "ze" },
    KanaPair { kana: "そ", romaji: "so" },
    KanaPair { kana: "ぞ", romaji: "zo" },
    KanaPair { kana: "た", romaji: "ta" },
    KanaPair { kana: "だ", romaji: "da" },
    KanaPair { kana: "ち", romaji: "chi" },
    KanaPair { kana: "ちゃ", romaji: "cha" },
    KanaPair { kana: "ちゅ", romaji: "chu" },
    KanaPair { kana: "ちょ", romaji: "cho" },
    KanaPair { kana: "ぢ", romaji: "ji" },
    KanaPair { kana: "ぢゃ", romaji: "ja" },
    KanaPair { kana: "ぢゅ", romaji: "ju" },
    KanaPair { kana: "ぢょ", romaji: "jo" },
    KanaPair { kana: "っ", romaji: "c" },
    KanaPair { kana: "っ", romaji: "k" },
    KanaPair { kana: "っ", romaji: "p" },
    KanaPair { kana: "っ", romaji: "s" },
    KanaPair { kana: "っ", romaji: "t" },
    KanaPair { kana: "つ", romaji: "tsu" },
    KanaPair { kana: "づ", romaji: "zu" },
    KanaPair { kana: "て", romaji: "te" },
    KanaPair { kana: "で", romaji: "de" },
    KanaPair { kana: "と", romaji: "to" },
    KanaPair { kana: "ど", romaji: "do" },
    KanaPair { kana: "な", romaji: "na" },
    KanaPair { kana: "に", romaji: "ni" },
    KanaPair { kana: "にゃ", romaji: "nya" },
    KanaPair { kana: "にゅ", romaji: "nyu" },
    KanaPair { kana: "にょ", romaji: "nyo" },
    KanaPair { kana: "ぬ", romaji: "nu" },
    KanaPair { kana: "ね", romaji: "ne" },
    KanaPair { kana: "の", romaji: "no" },
    KanaPair { kana: "は", romaji: "ha" },
    KanaPair { kana: "は", romaji: "wa" },
    KanaPair { kana: "ば", romaji: "ba" },
    KanaPair { kana: "ぱ", romaji: "pa" },
    KanaPair { kana: "ひ", romaji: "hi" },
    KanaPair { kana: "ひゃ", romaji: "hya" },
    KanaPair { kana: "ひゅ", romaji: "hyu" },
    KanaPair { kana: "ひょ", romaji: "hyo" },
    KanaPair { kana: "び", romaji: "bi" },
    KanaPair { kana: "びゃ", romaji: "bya" },
    KanaPair { kana: "びゅ", romaji: "byu" },
    KanaPair { kana: "びょ", romaji: "byo" },
    KanaPair { kana: "ぴ", romaji: "pi" },
    KanaPair { kana: "ぴゃ", romaji: "pya" },
    KanaPair { kana: "ぴゅ", romaji: "pyu" },
    KanaPair { kana: "ぴょ", romaji: "pyo" },
    KanaPair { kana: "ふ", romaji: "fu" },
    KanaPair { kana: "ぶ", romaji: "bu" },
    KanaPair { kana: "ぷ", romaji: "pu" },
    KanaPair { kana: "へ", romaji: "he" },
    KanaPair { kana: "へ", romaji: "e" },
    KanaPair { kana: "べ", romaji: "be" },
    KanaPair { kana: "ぺ", romaji: "pe" },
    KanaPair { kana: "ほ", romaji: "ho" },
    KanaPair { kana: "ぼ", romaji: "bo" },
    KanaPair { kana: "ぽ", romaji: "po" },
    KanaPair { kana: "ま", romaji: "ma" },
    KanaPair { kana: "み", romaji: "mi" },
    KanaPair { kana: "みゃ", romaji: "mya" },
    KanaPair { kana: "みゅ", romaji: "myu" },
    KanaPair { kana: "みょ", romaji: "myo" },
    KanaPair { kana: "む", romaji: "mu" },
    KanaPair { kana: "め", romaji: "me" },
    KanaPair { kana: "も", romaji: "mo" },
    KanaPair { kana: "や", romaji: "ya" },
    KanaPair { kana: "ゆ", romaji: "yu" },
    KanaPair { kana: "よ", romaji: "yo" },
    KanaPair { kana: "ら", romaji: "ra" },
    KanaPair { kana: "り", romaji: "ri" },
    KanaPair { kana: "りゃ", romaji: "rya" },
    KanaPair { kana: "りゅ", romaji: "ryu" },
    KanaPair { kana: "りょ", romaji: "ryo" },
    KanaPair { kana: "る", romaji: "ru" },
    KanaPair { kana: "れ", romaji: "re" },
    KanaPair { kana: "ろ", romaji: "ro" },
    KanaPair { kana: "わ", romaji: "wa" },
    KanaPair { kana: "ゐ", romaji: "wi" },
    KanaPair { kana: "ゑ", romaji: "we" },
    KanaPair { kana: "を", romaji: "wo" },
    KanaPair { kana: "ん", romaji: "m" },
    KanaPair { kana: "ん", romaji: "n" },
    KanaPair { kana: "ァ", romaji: "a" },
    KanaPair { kana: "ア", romaji: "a" },
    KanaPair { kana: "ィ", romaji: "i" },
    KanaPair { kana: "イ", romaji: "i" },
    KanaPair { kana: "イェ", romaji: "ye" },
    KanaPair { kana: "ゥ", romaji: "u" },
    KanaPair { kana: "ウ", romaji: "u" },
    KanaPair { kana: "ウィ", romaji: "wi" },
    KanaPair { kana: "ウェ", romaji: "we" },
    KanaPair { kana: "ウォ", romaji: "wo" },
    KanaPair { kana: "ェ", romaji: "e" },
    KanaPair { kana: "エ", romaji: "e" },
    KanaPair { kana: "ォ", romaji: "o" },
    KanaPair { kana: "オ", romaji: "o" },
    KanaPair { kana: "カ", romaji: "ka" },
    KanaPair { kana: "ガ", romaji: "ga" },
    KanaPair { kana: "キ", romaji: "ki" },
    KanaPair { kana: "キャ", romaji: "kya" },
    KanaPair { kana: "キュ", romaji: "kyu" },
    KanaPair { kana: "キョ", romaji: "kyo" },
    KanaPair { kana: "ギ", romaji: "gi" },
    KanaPair { kana: "ギャ", romaji: "gya" },
    KanaPair { kana: "ギュ", romaji: "gyu" },
    KanaPair { kana: "ギョ", romaji: "gyo" },
    KanaPair { kana: "ク", romaji: "ku" },
    KanaPair { kana: "グ", romaji: "gu" },
    KanaPair { kana: "ケ", romaji: "ke" },
    KanaPair { kana: "ゲ", romaji: "ge" },
    KanaPair { kana: "コ", romaji: "ko" },
    KanaPair { kana: "ゴ", romaji: "go" },
    KanaPair { kana: "サ", romaji: "sa" },
    KanaPair { kana: "ザ", romaji: "za" },
    KanaPair { kana: "シ", romaji: "shi" },
    KanaPair { kana: "シェ", romaji: "she" },
    KanaPair { kana: "シャ", romaji: "sha" },
    KanaPair { kana: "シュ", romaji: "shu" },
    KanaPair { kana: "ショ", romaji: "sho" },
    KanaPair { kana: "ジ", romaji: "ji" },
    KanaPair { kana: "ジェ", romaji: "je" },
    KanaPair { kana: "ジャ", romaji: "ja" },
    KanaPair { kana: "ジュ", romaji: "ju" },
    KanaPair { kana: "ジョ", romaji: "jo" },
    KanaPair { kana: "ス", romaji: "su" },
    KanaPair { kana: "ズ", romaji: "zu" },
    KanaPair { kana: "セ", romaji: "se" },
    KanaPair { kana: "ゼ", romaji: "ze" },
    KanaPair { kana: "ソ", romaji: "so" },
    KanaPair { kana: "ゾ", romaji: "zo" },
    KanaPair { kana: "タ", romaji: "ta" },
    KanaPair { kana: "ダ", romaji: "da" },
    KanaPair { kana: "チ", romaji: "chi" },
    KanaPair { kana: "チェ", romaji: "che" },
    KanaPair { kana: "チャ", romaji: "cha" },
    KanaPair { kana: "チュ", romaji: "chu" },
    KanaPair { kana: "チョ", romaji: "cho" },
    KanaPair { kana: "ヂ", romaji: "ji" },
    KanaPair { kana: "ヂャ", romaji: "ja" },
    KanaPair { kana: "ヂュ", romaji: "ju" },
    KanaPair { kana: "ヂョ", romaji: "jo" },
    KanaPair { kana: "ッ", romaji: "c" },
    KanaPair { kana: "ッ", romaji: "k" },
    KanaPair { kana: "ッ", romaji: "p" },
    KanaPair { kana: "ッ", romaji: "s" },
    KanaPair { kana: "ッ", romaji: "t" },
    KanaPair { kana: "ツ", romaji: "tsu" },
    KanaPair { kana: "ツァ", romaji: "tsa" },
    KanaPair { kana: "ツィ", romaji: "tsi" },
    KanaPair { kana: "ツェ", romaji: "tse" },
    KanaPair { kana: "ツォ", romaji: "tso" },
    KanaPair { kana: "ヅ", romaji: "zu" },
    KanaPair { kana: "テ", romaji: "te" },
    KanaPair { kana: "ティ", romaji: "ti" },
    KanaPair { kana: "テゥ", romaji: "tu" },
    KanaPair { kana: "テュ", romaji: "tyu" },
    KanaPair { kana: "デ", romaji: "de" },
    KanaPair { kana: "ディ", romaji: "di" },
    KanaPair { kana: "デゥ", romaji: "du" },
    KanaPair { kana: "デゥ", romaji: "dyu" },
    KanaPair { kana: "ト", romaji: "to" },
    KanaPair { kana: "ド", romaji: "do" },
    KanaPair { kana: "ナ", romaji: "na" },
    KanaPair { kana: "ニ", romaji: "ni" },
    KanaPair { kana: "ニャ", romaji: "nya" },
    KanaPair { kana: "ニュ", romaji: "nyu" },
    KanaPair { kana: "ニョ", romaji: "nyo" },
    KanaPair { kana: "ヌ", romaji: "nu" },
    KanaPair { kana: "ネ", romaji: "ne" },
    KanaPair { kana: "ノ", romaji: "no" },
    KanaPair { kana: "ハ", romaji: "ha" },
    KanaPair { kana: "バ", romaji: "ba" },
    KanaPair { kana: "パ", romaji: "pa" },
    KanaPair { kana: "ヒ", romaji: "hi" },
    KanaPair { kana: "ヒャ", romaji: "hya" },
    KanaPair { kana: "ヒュ", romaji: "hyu" },
    KanaPair { kana: "ヒョ", romaji: "hyo" },
    KanaPair { kana: "ビ", romaji: "bi" },
    KanaPair { kana: "ビャ", romaji: "bya" },
    KanaPair { kana: "ビュ", romaji: "byu" },
    KanaPair { kana: "ビョ", romaji: "byo" },
    KanaPair { kana: "ピ", romaji: "pi" },
    KanaPair { kana: "ピャ", romaji: "pya" },
    KanaPair { kana: "ピュ", romaji: "pyu" },
    KanaPair { kana: "ピョ", romaji: "pyo" },
    KanaPair { kana: "フ", romaji: "fu" },
    KanaPair { kana: "ファ", romaji: "fa" },
    KanaPair { kana: "フィ", romaji: "fi" },
    KanaPair { kana: "フェ", romaji: "fe" },
    KanaPair { kana: "フォ", romaji: "fo" },
    KanaPair { kana: "フュ", romaji: "fyu" },
    KanaPair { kana: "ブ", romaji: "bu" },
    KanaPair { kana: "プ", romaji: "pu" },
    KanaPair { kana: "ヘ", romaji: "he" },
    KanaPair { kana: "ベ", romaji: "be" },
    KanaPair { kana: "ペ", romaji: "pe" },
    KanaPair { kana: "ホ", romaji: "ho" },
    KanaPair { kana: "ボ", romaji: "bo" },
    KanaPair { kana: "ポ", romaji: "po" },
    KanaPair { kana: "マ", romaji: "ma" },
    KanaPair { kana: "ミ", romaji: "mi" },
    KanaPair { kana: "ミャ", romaji: "mya" },
    KanaPair { kana: "ミュ", romaji: "myu" },
    KanaPair { kana: "ミョ", romaji: "myo" },
    KanaPair { kana: "ム", romaji: "mu" },
    KanaPair { kana: "メ", romaji: "me" },
    KanaPair { kana: "モ", romaji: "mo" },
    KanaPair { kana: "ヤ", romaji: "ya" },
    KanaPair { kana: "ユ", romaji: "yu" },
    KanaPair { kana: "ヨ", romaji: "yo" },
    KanaPair { kana: "ラ", romaji: "ra" },
    KanaPair { kana: "リ", romaji: "ri" },
    KanaPair { kana: "リャ", romaji: "rya" },
    KanaPair { kana: "リュ", romaji: "ryu" },
    KanaPair { kana: "リョ", romaji: "ryo" },
    KanaPair { kana: "ル", romaji: "ru" },
    KanaPair { kana: "レ", romaji: "re" },
    KanaPair { kana: "ロ", romaji: "ro" },
    KanaPair { kana: "ワ", romaji: "wa" },
    KanaPair { kana: "ヰ", romaji: "wi" },
    KanaPair { kana: "ヱ", romaji: "we" },
    KanaPair { kana: "ヲ", romaji: "wo" },
    KanaPair { kana: "ン", romaji: "m" },
    KanaPair { kana: "ン", romaji: "n" },
    KanaPair { kana: "ヴ", romaji: "vu" },
    KanaPair { kana: "ヴァ", romaji: "va" },
    KanaPair { kana: "ヴィ", romaji: "vi" },
    KanaPair { kana: "ヴェ", romaji: "ve" },
    KanaPair { kana: "ヴォ", romaji: "vo" },
    KanaPair { kana: "ヴャ", romaji: "vya" },
    KanaPair { kana: "ヴュ", romaji: "vyu" },
    KanaPair { kana: "ヴョ", romaji: "vyo" },
    KanaPair { kana: "ー", romaji: "a" },
    KanaPair { kana: "ー", romaji: "e" },
    KanaPair { kana: "ー", romaji: "i" },
    KanaPair { kana: "ー", romaji: "o" },
    KanaPair { kana: "ー", romaji: "u" },
];

/// Complete romaji-to-kana table (sorted by `romaji`, matching upstream `kana_table.cpp`).
const ROMAJI_TO_KANA: &[KanaPair] = &[
    KanaPair { kana: "ぁ", romaji: "a" },
    KanaPair { kana: "あ", romaji: "a" },
    KanaPair { kana: "ァ", romaji: "a" },
    KanaPair { kana: "ア", romaji: "a" },
    KanaPair { kana: "ー", romaji: "a" },
    KanaPair { kana: "ば", romaji: "ba" },
    KanaPair { kana: "バ", romaji: "ba" },
    KanaPair { kana: "べ", romaji: "be" },
    KanaPair { kana: "ベ", romaji: "be" },
    KanaPair { kana: "び", romaji: "bi" },
    KanaPair { kana: "ビ", romaji: "bi" },
    KanaPair { kana: "ぼ", romaji: "bo" },
    KanaPair { kana: "ボ", romaji: "bo" },
    KanaPair { kana: "ぶ", romaji: "bu" },
    KanaPair { kana: "ブ", romaji: "bu" },
    KanaPair { kana: "びゃ", romaji: "bya" },
    KanaPair { kana: "ビャ", romaji: "bya" },
    KanaPair { kana: "びょ", romaji: "byo" },
    KanaPair { kana: "ビョ", romaji: "byo" },
    KanaPair { kana: "びゅ", romaji: "byu" },
    KanaPair { kana: "ビュ", romaji: "byu" },
    KanaPair { kana: "っ", romaji: "c" },
    KanaPair { kana: "ッ", romaji: "c" },
    KanaPair { kana: "ちゃ", romaji: "cha" },
    KanaPair { kana: "チャ", romaji: "cha" },
    KanaPair { kana: "チェ", romaji: "che" },
    KanaPair { kana: "ち", romaji: "chi" },
    KanaPair { kana: "チ", romaji: "chi" },
    KanaPair { kana: "ちょ", romaji: "cho" },
    KanaPair { kana: "チョ", romaji: "cho" },
    KanaPair { kana: "ちゅ", romaji: "chu" },
    KanaPair { kana: "チュ", romaji: "chu" },
    KanaPair { kana: "だ", romaji: "da" },
    KanaPair { kana: "ダ", romaji: "da" },
    KanaPair { kana: "で", romaji: "de" },
    KanaPair { kana: "デ", romaji: "de" },
    KanaPair { kana: "ディ", romaji: "di" },
    KanaPair { kana: "ど", romaji: "do" },
    KanaPair { kana: "ド", romaji: "do" },
    KanaPair { kana: "デゥ", romaji: "du" },
    KanaPair { kana: "デゥ", romaji: "dyu" },
    KanaPair { kana: "ぇ", romaji: "e" },
    KanaPair { kana: "え", romaji: "e" },
    KanaPair { kana: "ェ", romaji: "e" },
    KanaPair { kana: "エ", romaji: "e" },
    KanaPair { kana: "ー", romaji: "e" },
    KanaPair { kana: "ファ", romaji: "fa" },
    KanaPair { kana: "フェ", romaji: "fe" },
    KanaPair { kana: "フィ", romaji: "fi" },
    KanaPair { kana: "フォ", romaji: "fo" },
    KanaPair { kana: "ふ", romaji: "fu" },
    KanaPair { kana: "フ", romaji: "fu" },
    KanaPair { kana: "フュ", romaji: "fyu" },
    KanaPair { kana: "が", romaji: "ga" },
    KanaPair { kana: "ガ", romaji: "ga" },
    KanaPair { kana: "げ", romaji: "ge" },
    KanaPair { kana: "ゲ", romaji: "ge" },
    KanaPair { kana: "ぎ", romaji: "gi" },
    KanaPair { kana: "ギ", romaji: "gi" },
    KanaPair { kana: "ご", romaji: "go" },
    KanaPair { kana: "ゴ", romaji: "go" },
    KanaPair { kana: "ぐ", romaji: "gu" },
    KanaPair { kana: "グ", romaji: "gu" },
    KanaPair { kana: "ぎゃ", romaji: "gya" },
    KanaPair { kana: "ギャ", romaji: "gya" },
    KanaPair { kana: "ぎょ", romaji: "gyo" },
    KanaPair { kana: "ギョ", romaji: "gyo" },
    KanaPair { kana: "ぎゅ", romaji: "gyu" },
    KanaPair { kana: "ギュ", romaji: "gyu" },
    KanaPair { kana: "は", romaji: "ha" },
    KanaPair { kana: "ハ", romaji: "ha" },
    KanaPair { kana: "へ", romaji: "he" },
    KanaPair { kana: "ヘ", romaji: "he" },
    KanaPair { kana: "ひ", romaji: "hi" },
    KanaPair { kana: "ヒ", romaji: "hi" },
    KanaPair { kana: "ほ", romaji: "ho" },
    KanaPair { kana: "ホ", romaji: "ho" },
    KanaPair { kana: "ひゃ", romaji: "hya" },
    KanaPair { kana: "ヒャ", romaji: "hya" },
    KanaPair { kana: "ひょ", romaji: "hyo" },
    KanaPair { kana: "ヒョ", romaji: "hyo" },
    KanaPair { kana: "ひゅ", romaji: "hyu" },
    KanaPair { kana: "ヒュ", romaji: "hyu" },
    KanaPair { kana: "ぃ", romaji: "i" },
    KanaPair { kana: "い", romaji: "i" },
    KanaPair { kana: "ィ", romaji: "i" },
    KanaPair { kana: "イ", romaji: "i" },
    KanaPair { kana: "ー", romaji: "i" },
    KanaPair { kana: "じゃ", romaji: "ja" },
    KanaPair { kana: "ぢゃ", romaji: "ja" },
    KanaPair { kana: "ジャ", romaji: "ja" },
    KanaPair { kana: "ヂャ", romaji: "ja" },
    KanaPair { kana: "ジェ", romaji: "je" },
    KanaPair { kana: "じ", romaji: "ji" },
    KanaPair { kana: "ぢ", romaji: "ji" },
    KanaPair { kana: "ジ", romaji: "ji" },
    KanaPair { kana: "ヂ", romaji: "ji" },
    KanaPair { kana: "じょ", romaji: "jo" },
    KanaPair { kana: "ぢょ", romaji: "jo" },
    KanaPair { kana: "ジョ", romaji: "jo" },
    KanaPair { kana: "ヂョ", romaji: "jo" },
    KanaPair { kana: "じゅ", romaji: "ju" },
    KanaPair { kana: "ぢゅ", romaji: "ju" },
    KanaPair { kana: "ジュ", romaji: "ju" },
    KanaPair { kana: "ヂュ", romaji: "ju" },
    KanaPair { kana: "っ", romaji: "k" },
    KanaPair { kana: "ッ", romaji: "k" },
    KanaPair { kana: "か", romaji: "ka" },
    KanaPair { kana: "カ", romaji: "ka" },
    KanaPair { kana: "け", romaji: "ke" },
    KanaPair { kana: "ケ", romaji: "ke" },
    KanaPair { kana: "き", romaji: "ki" },
    KanaPair { kana: "キ", romaji: "ki" },
    KanaPair { kana: "こ", romaji: "ko" },
    KanaPair { kana: "コ", romaji: "ko" },
    KanaPair { kana: "く", romaji: "ku" },
    KanaPair { kana: "ク", romaji: "ku" },
    KanaPair { kana: "きゃ", romaji: "kya" },
    KanaPair { kana: "キャ", romaji: "kya" },
    KanaPair { kana: "きょ", romaji: "kyo" },
    KanaPair { kana: "キョ", romaji: "kyo" },
    KanaPair { kana: "きゅ", romaji: "kyu" },
    KanaPair { kana: "キュ", romaji: "kyu" },
    KanaPair { kana: "ん", romaji: "m" },
    KanaPair { kana: "ン", romaji: "m" },
    KanaPair { kana: "ま", romaji: "ma" },
    KanaPair { kana: "マ", romaji: "ma" },
    KanaPair { kana: "め", romaji: "me" },
    KanaPair { kana: "メ", romaji: "me" },
    KanaPair { kana: "み", romaji: "mi" },
    KanaPair { kana: "ミ", romaji: "mi" },
    KanaPair { kana: "も", romaji: "mo" },
    KanaPair { kana: "モ", romaji: "mo" },
    KanaPair { kana: "む", romaji: "mu" },
    KanaPair { kana: "ム", romaji: "mu" },
    KanaPair { kana: "みゃ", romaji: "mya" },
    KanaPair { kana: "ミャ", romaji: "mya" },
    KanaPair { kana: "みょ", romaji: "myo" },
    KanaPair { kana: "ミョ", romaji: "myo" },
    KanaPair { kana: "みゅ", romaji: "myu" },
    KanaPair { kana: "ミュ", romaji: "myu" },
    KanaPair { kana: "ん", romaji: "n" },
    KanaPair { kana: "ン", romaji: "n" },
    KanaPair { kana: "な", romaji: "na" },
    KanaPair { kana: "ナ", romaji: "na" },
    KanaPair { kana: "ね", romaji: "ne" },
    KanaPair { kana: "ネ", romaji: "ne" },
    KanaPair { kana: "に", romaji: "ni" },
    KanaPair { kana: "ニ", romaji: "ni" },
    KanaPair { kana: "の", romaji: "no" },
    KanaPair { kana: "ノ", romaji: "no" },
    KanaPair { kana: "ぬ", romaji: "nu" },
    KanaPair { kana: "ヌ", romaji: "nu" },
    KanaPair { kana: "にゃ", romaji: "nya" },
    KanaPair { kana: "ニャ", romaji: "nya" },
    KanaPair { kana: "にょ", romaji: "nyo" },
    KanaPair { kana: "ニョ", romaji: "nyo" },
    KanaPair { kana: "にゅ", romaji: "nyu" },
    KanaPair { kana: "ニュ", romaji: "nyu" },
    KanaPair { kana: "ぉ", romaji: "o" },
    KanaPair { kana: "お", romaji: "o" },
    KanaPair { kana: "ォ", romaji: "o" },
    KanaPair { kana: "オ", romaji: "o" },
    KanaPair { kana: "ー", romaji: "o" },
    KanaPair { kana: "っ", romaji: "p" },
    KanaPair { kana: "ッ", romaji: "p" },
    KanaPair { kana: "ぱ", romaji: "pa" },
    KanaPair { kana: "パ", romaji: "pa" },
    KanaPair { kana: "ぺ", romaji: "pe" },
    KanaPair { kana: "ペ", romaji: "pe" },
    KanaPair { kana: "ぴ", romaji: "pi" },
    KanaPair { kana: "ピ", romaji: "pi" },
    KanaPair { kana: "ぽ", romaji: "po" },
    KanaPair { kana: "ポ", romaji: "po" },
    KanaPair { kana: "ぷ", romaji: "pu" },
    KanaPair { kana: "プ", romaji: "pu" },
    KanaPair { kana: "ぴゃ", romaji: "pya" },
    KanaPair { kana: "ピャ", romaji: "pya" },
    KanaPair { kana: "ぴょ", romaji: "pyo" },
    KanaPair { kana: "ピョ", romaji: "pyo" },
    KanaPair { kana: "ぴゅ", romaji: "pyu" },
    KanaPair { kana: "ピュ", romaji: "pyu" },
    KanaPair { kana: "ら", romaji: "ra" },
    KanaPair { kana: "ラ", romaji: "ra" },
    KanaPair { kana: "れ", romaji: "re" },
    KanaPair { kana: "レ", romaji: "re" },
    KanaPair { kana: "り", romaji: "ri" },
    KanaPair { kana: "リ", romaji: "ri" },
    KanaPair { kana: "ろ", romaji: "ro" },
    KanaPair { kana: "ロ", romaji: "ro" },
    KanaPair { kana: "る", romaji: "ru" },
    KanaPair { kana: "ル", romaji: "ru" },
    KanaPair { kana: "りゃ", romaji: "rya" },
    KanaPair { kana: "リャ", romaji: "rya" },
    KanaPair { kana: "りょ", romaji: "ryo" },
    KanaPair { kana: "リョ", romaji: "ryo" },
    KanaPair { kana: "りゅ", romaji: "ryu" },
    KanaPair { kana: "リュ", romaji: "ryu" },
    KanaPair { kana: "っ", romaji: "s" },
    KanaPair { kana: "ッ", romaji: "s" },
    KanaPair { kana: "さ", romaji: "sa" },
    KanaPair { kana: "サ", romaji: "sa" },
    KanaPair { kana: "せ", romaji: "se" },
    KanaPair { kana: "セ", romaji: "se" },
    KanaPair { kana: "しゃ", romaji: "sha" },
    KanaPair { kana: "シャ", romaji: "sha" },
    KanaPair { kana: "シェ", romaji: "she" },
    KanaPair { kana: "し", romaji: "shi" },
    KanaPair { kana: "シ", romaji: "shi" },
    KanaPair { kana: "しょ", romaji: "sho" },
    KanaPair { kana: "ショ", romaji: "sho" },
    KanaPair { kana: "しゅ", romaji: "shu" },
    KanaPair { kana: "シュ", romaji: "shu" },
    KanaPair { kana: "そ", romaji: "so" },
    KanaPair { kana: "ソ", romaji: "so" },
    KanaPair { kana: "す", romaji: "su" },
    KanaPair { kana: "ス", romaji: "su" },
    KanaPair { kana: "っ", romaji: "t" },
    KanaPair { kana: "ッ", romaji: "t" },
    KanaPair { kana: "た", romaji: "ta" },
    KanaPair { kana: "タ", romaji: "ta" },
    KanaPair { kana: "て", romaji: "te" },
    KanaPair { kana: "テ", romaji: "te" },
    KanaPair { kana: "ティ", romaji: "ti" },
    KanaPair { kana: "と", romaji: "to" },
    KanaPair { kana: "ト", romaji: "to" },
    KanaPair { kana: "ツァ", romaji: "tsa" },
    KanaPair { kana: "ツェ", romaji: "tse" },
    KanaPair { kana: "ツィ", romaji: "tsi" },
    KanaPair { kana: "ツォ", romaji: "tso" },
    KanaPair { kana: "つ", romaji: "tsu" },
    KanaPair { kana: "ツ", romaji: "tsu" },
    KanaPair { kana: "テゥ", romaji: "tu" },
    KanaPair { kana: "テュ", romaji: "tyu" },
    KanaPair { kana: "ぅ", romaji: "u" },
    KanaPair { kana: "う", romaji: "u" },
    KanaPair { kana: "ゥ", romaji: "u" },
    KanaPair { kana: "ウ", romaji: "u" },
    KanaPair { kana: "ー", romaji: "u" },
    KanaPair { kana: "ヴァ", romaji: "va" },
    KanaPair { kana: "ヴェ", romaji: "ve" },
    KanaPair { kana: "ヴィ", romaji: "vi" },
    KanaPair { kana: "ヴォ", romaji: "vo" },
    KanaPair { kana: "ヴ", romaji: "vu" },
    KanaPair { kana: "ヴャ", romaji: "vya" },
    KanaPair { kana: "ヴョ", romaji: "vyo" },
    KanaPair { kana: "ヴュ", romaji: "vyu" },
    KanaPair { kana: "は", romaji: "wa" },
    KanaPair { kana: "わ", romaji: "wa" },
    KanaPair { kana: "ワ", romaji: "wa" },
    KanaPair { kana: "ゑ", romaji: "we" },
    KanaPair { kana: "ウェ", romaji: "we" },
    KanaPair { kana: "ヱ", romaji: "we" },
    KanaPair { kana: "ゐ", romaji: "wi" },
    KanaPair { kana: "ウィ", romaji: "wi" },
    KanaPair { kana: "ヰ", romaji: "wi" },
    KanaPair { kana: "を", romaji: "wo" },
    KanaPair { kana: "ウォ", romaji: "wo" },
    KanaPair { kana: "ヲ", romaji: "wo" },
    KanaPair { kana: "や", romaji: "ya" },
    KanaPair { kana: "ヤ", romaji: "ya" },
    KanaPair { kana: "イェ", romaji: "ye" },
    KanaPair { kana: "よ", romaji: "yo" },
    KanaPair { kana: "ヨ", romaji: "yo" },
    KanaPair { kana: "ゆ", romaji: "yu" },
    KanaPair { kana: "ユ", romaji: "yu" },
    KanaPair { kana: "ざ", romaji: "za" },
    KanaPair { kana: "ザ", romaji: "za" },
    KanaPair { kana: "ぜ", romaji: "ze" },
    KanaPair { kana: "ゼ", romaji: "ze" },
    KanaPair { kana: "ぞ", romaji: "zo" },
    KanaPair { kana: "ゾ", romaji: "zo" },
    KanaPair { kana: "ず", romaji: "zu" },
    KanaPair { kana: "づ", romaji: "zu" },
    KanaPair { kana: "ズ", romaji: "zu" },
    KanaPair { kana: "ヅ", romaji: "zu" },
];

/// Return all possible romaji readings for an exact kana sequence (1 or 2 kana chars).
pub fn kana_to_romaji(kana: &str) -> Vec<&'static str> {
    let start = KANA_TO_ROMAJI.partition_point(|kp| kp.kana < kana);
    let mut ret = Vec::new();
    for kp in &KANA_TO_ROMAJI[start..] {
        if kp.kana != kana {
            break;
        }
        ret.push(kp.romaji);
    }
    ret
}

/// Return all kana entries matching the longest romaji prefix (length 3, 2, or 1) of `romaji`.
pub fn romaji_to_kana(romaji: &str) -> &'static [KanaPair] {
    let max_len = romaji.len().min(3);
    for len in (1..=max_len).rev() {
        if !romaji.is_char_boundary(len) {
            continue;
        }
        let prefix = &romaji[..len];
        let start = ROMAJI_TO_KANA.partition_point(|kp| kp.romaji < prefix);
        let end = ROMAJI_TO_KANA.partition_point(|kp| kp.romaji <= prefix);
        if start < end {
            return &ROMAJI_TO_KANA[start..end];
        }
    }
    &[]
}

/// Primary-level comparison (case-insensitive, accent-insensitive, fullwidth-insensitive,
/// matching ICU `Collator::PRIMARY` behavior for karaoke matching).
fn primary_normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.nfkd() {
        // Skip combining diacritical marks (Mn)
        if matches!(c, '\u{0300}'..='\u{036F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}') {
            continue;
        }
        for lc in c.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

fn primary_equal(a: &str, b: &str) -> bool {
    primary_normalize(a) == primary_normalize(b)
}

/// Result of automatic karaoke syllable matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KaraokeMatchResult {
    /// Number of source syllables matched.
    pub source_length: usize,
    /// Number of destination grapheme clusters matched.
    pub destination_length: usize,
}

/// Automatically match the beginning of `source_strings` against `dest_string`
/// using direct primary matching, kana<->romaji conversion, and 3-char kana lookahead.
pub fn auto_match_karaoke(source_strings: &[&str], dest_string: &str) -> KaraokeMatchResult {
    let mut result = KaraokeMatchResult {
        source_length: 0,
        destination_length: 0,
    };
    if source_strings.is_empty() {
        return result;
    }
    result.source_length = 1;

    let src_str = source_strings[0].to_lowercase();
    let src_graphemes: Vec<(usize, &str)> = src_str.grapheme_indices(true).collect();
    let dst_graphemes: Vec<(usize, &str)> = dest_string.grapheme_indices(true).collect();

    let mut src_idx = 0usize;
    let mut dst_idx = 0usize;

    let eat_whitespace = |src_idx: &mut usize, dst_idx: &mut usize, res: &mut KaraokeMatchResult| -> bool {
        while *src_idx < src_graphemes.len() && is_unicode_whitespace(src_graphemes[*src_idx].1) {
            *src_idx += 1;
        }
        while *dst_idx < dst_graphemes.len() && is_unicode_whitespace(dst_graphemes[*dst_idx].1) {
            *dst_idx += 1;
            res.destination_length += 1;
        }
        if *dst_idx >= dst_graphemes.len() {
            res.source_length = source_strings.len();
            return true;
        }
        *src_idx >= src_graphemes.len()
    };

    if eat_whitespace(&mut src_idx, &mut dst_idx, &mut result) {
        return result;
    }

    while src_idx < src_graphemes.len() {
        while src_idx < src_graphemes.len()
            && dst_idx < dst_graphemes.len()
            && primary_equal(src_graphemes[src_idx].1, dst_graphemes[dst_idx].1)
        {
            src_idx += 1;
            dst_idx += 1;
            result.destination_length += 1;
            if eat_whitespace(&mut src_idx, &mut dst_idx, &mut result) {
                return result;
            }
        }

        if src_idx >= src_graphemes.len() || dst_idx >= dst_graphemes.len() {
            break;
        }

        let src_rem = &src_str[src_graphemes[src_idx].0..];
        let dst_rem = &dest_string[dst_graphemes[dst_idx].0..];

        let mut matched = false;
        for pair in romaji_to_kana(src_rem) {
            if !dst_rem.starts_with(pair.kana) {
                continue;
            }
            src_idx += pair.romaji.len();
            let count = pair.kana.len() / 3;
            result.destination_length += count;
            dst_idx += count;

            if eat_whitespace(&mut src_idx, &mut dst_idx, &mut result) {
                return result;
            }
            matched = true;
            break;
        }
        if !matched {
            break;
        }
    }

    // If only one grapheme left in dst, consume all remaining source syllables
    if dst_idx + 1 >= dst_graphemes.len() {
        result.source_length = source_strings.len();
        result.destination_length += 1;
        return result;
    }

    const MAX_CHARACTER_LENGTH: usize = 5;
    const DST_LOOKAHEAD_MAX: usize = 3;

    for lookahead in 0..DST_LOOKAHEAD_MAX {
        dst_idx += 1;
        if dst_idx >= dst_graphemes.len() {
            break;
        }
        let (byte_pos, cur) = dst_graphemes[dst_idx];
        if cur.len() != 3 || cur.as_bytes()[0] != 0xE3 {
            continue;
        }

        let mut translit: Vec<&'static str> = Vec::new();
        if byte_pos + 6 <= dest_string.len() && dest_string.is_char_boundary(byte_pos + 6) {
            translit.extend(kana_to_romaji(&dest_string[byte_pos..byte_pos + 6]));
        }
        translit.extend(kana_to_romaji(cur));

        let src_lookahead_max = (lookahead + 1) * MAX_CHARACTER_LENGTH;
        let mut src_lookahead_pos = 0usize;
        for &syl in source_strings {
            if is_unicode_whitespace(syl) {
                continue;
            }
            src_lookahead_pos += 1;
            if src_lookahead_pos == 1 {
                continue;
            }
            if src_lookahead_pos > src_lookahead_max {
                break;
            }

            let lsyl = syl.to_lowercase();
            let hits = syl.starts_with(cur) || translit.iter().any(|&s| lsyl.starts_with(s));
            if !hits {
                continue;
            }

            if src_lookahead_pos == 2 {
                result.destination_length += lookahead + 1;
                return result;
            }

            result.destination_length += 1;
            result.source_length =
                ((src_lookahead_pos as f64 - 1.0) / (lookahead as f64 + 1.0) + 0.5) as usize;
            return result;
        }
    }

    result.destination_length = result.destination_length.max(1);
    result
}

/// One accepted group mapping source syllables `[src_start..src_end)` to destination substring `[dst_start..dst_end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchGroupRange {
    pub src_start: usize,
    pub src_len: usize,
    pub dst_start_char: usize,
    pub dst_len_char: usize,
}

/// Interactive karaoke timing copier / matcher (e.g. Kanji Timer).
#[derive(Debug, Default, Clone)]
pub struct KaraokeMatcher {
    syllables: Vec<KaraokeSyllable>,
    destination_str: String,
    character_positions: Vec<usize>,
    matched_groups: Vec<MatchGroupRange>,
    src_start: usize,
    src_len: usize,
    dst_start: usize,
    dst_len: usize,
}

impl KaraokeMatcher {
    /// Create a new empty `KaraokeMatcher`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Initialize source syllables and destination text.
    pub fn set_input_data(&mut self, src: Vec<KaraokeSyllable>, dst: String) {
        self.syllables = src;
        self.matched_groups.clear();
        self.character_positions.clear();
        self.src_start = 0;
        self.src_len = if self.syllables.is_empty() { 0 } else { 1 };

        self.destination_str = dst;
        for (idx, _) in self.destination_str.grapheme_indices(true) {
            self.character_positions.push(idx);
        }
        self.character_positions.push(self.destination_str.len());
        self.dst_start = 0;
        self.dst_len = if self.character_positions.len() > 1 { 1 } else { 0 };
    }

    /// Generate the matched karaoke output string with `{\k<cs>}` tags.
    pub fn get_output_line(&self) -> String {
        let mut res = String::new();
        for g in &self.matched_groups {
            let duration: i32 = self.syllables[g.src_start..g.src_start + g.src_len]
                .iter()
                .map(|s| s.duration)
                .sum();
            let dst_slice = self.dst_slice(g.dst_start_char, g.dst_len_char);
            res.push_str(&format!("{{\\k{}}}{}", duration / 10, dst_slice));
        }
        res
    }

    fn dst_slice(&self, start_char: usize, len_char: usize) -> &str {
        if self.character_positions.is_empty() {
            return "";
        }
        let b0 = self.character_positions[start_char];
        let b1 = self.character_positions[start_char + len_char];
        &self.destination_str[b0..b1]
    }

    pub fn increase_source_match(&mut self) -> bool {
        if self.src_start + self.src_len < self.syllables.len() {
            self.src_len += 1;
            true
        } else {
            false
        }
    }

    pub fn decrease_source_match(&mut self) -> bool {
        if self.src_len > 0 {
            self.src_len -= 1;
            true
        } else {
            false
        }
    }

    pub fn increase_destination_match(&mut self) -> bool {
        if self.dst_start + self.dst_len + 1 < self.character_positions.len() {
            self.dst_len += 1;
            true
        } else {
            false
        }
    }

    pub fn decrease_destination_match(&mut self) -> bool {
        if self.dst_len > 0 {
            self.dst_len -= 1;
            true
        } else {
            false
        }
    }

    /// Run [`auto_match_karaoke`] on the remaining unmatched source/destination.
    pub fn auto_match_japanese(&mut self) {
        let source: Vec<&str> = self.syllables[self.src_start..]
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        let dst_pos = self.character_positions.get(self.dst_start).copied().unwrap_or(0);
        let res = auto_match_karaoke(&source, &self.destination_str[dst_pos..]);
        self.src_len = res.source_length;
        self.dst_len = res.destination_length;
    }

    /// Accept the current selection as a matched group and advance to the next item.
    pub fn accept_match(&mut self) -> bool {
        if self.src_len == 0 && self.dst_len == 0 {
            return false;
        }
        self.matched_groups.push(MatchGroupRange {
            src_start: self.src_start,
            src_len: self.src_len,
            dst_start_char: self.dst_start,
            dst_len_char: self.dst_len,
        });
        self.src_start += self.src_len;
        self.dst_start += self.dst_len;
        self.src_len = 0;
        self.dst_len = 0;
        self.increase_source_match();
        self.increase_destination_match();
        true
    }

    /// Undo the last accepted match group.
    pub fn undo_match(&mut self) -> bool {
        let Some(group) = self.matched_groups.pop() else {
            return false;
        };
        self.src_start = group.src_start;
        self.src_len = group.src_len;
        self.dst_start = group.dst_start_char;
        self.dst_len = group.dst_len_char;
        true
    }

    pub fn matched_groups(&self) -> &[MatchGroupRange] {
        &self.matched_groups
    }

    pub fn current_source_selection(&self) -> &[KaraokeSyllable] {
        &self.syllables[self.src_start..self.src_start + self.src_len]
    }

    pub fn unmatched_source(&self) -> &[KaraokeSyllable] {
        &self.syllables[self.src_start + self.src_len..]
    }

    pub fn current_destination_selection(&self) -> &str {
        self.dst_slice(self.dst_start, self.dst_len)
    }

    pub fn unmatched_destination(&self) -> &str {
        if self.character_positions.is_empty() {
            return "";
        }
        let b = self.character_positions[self.dst_start + self.dst_len];
        &self.destination_str[b..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn kana_tables_are_sorted() {
        assert!(KANA_TO_ROMAJI.windows(2).all(|w| w[0].kana <= w[1].kana));
        assert!(ROMAJI_TO_KANA.windows(2).all(|w| w[0].romaji <= w[1].romaji));
    }

    #[test]
    fn kana_table_lookups() {
        assert_eq!(kana_to_romaji("は"), vec!["ha", "wa"]);
        assert_eq!(kana_to_romaji("へ"), vec!["he", "e"]);
        assert_eq!(kana_to_romaji("きゃ"), vec!["kya"]);
        assert!(romaji_to_kana("sha").iter().any(|p| p.kana == "しゃ"));
        assert!(romaji_to_kana("tta").iter().any(|p| p.kana == "っ"));
    }

    #[test]
    fn auto_match_upstream_cases() {
        assert_eq!(
            auto_match_karaoke(&["Bo", "ku", "wa"], "僕は"),
            KaraokeMatchResult { source_length: 2, destination_length: 1 }
        );
        assert_eq!(
            auto_match_karaoke(&["Bo", "ku", "e"], "僕へ"),
            KaraokeMatchResult { source_length: 2, destination_length: 1 }
        );
        assert_eq!(
            auto_match_karaoke(&["shi", "tta", ""], "知った"),
            KaraokeMatchResult { source_length: 1, destination_length: 1 }
        );
        assert_eq!(
            auto_match_karaoke(&["tta", ""], "った"),
            KaraokeMatchResult { source_length: 2, destination_length: 2 }
        );
        assert_eq!(
            auto_match_karaoke(&["ab", "cd"], "ａｂc"),
            KaraokeMatchResult { source_length: 1, destination_length: 2 }
        );
        assert_eq!(
            auto_match_karaoke(&["Oh... ", "Nan", "ka ", "ta", "ri", "nai"], "Oh…なんか足りない"),
            KaraokeMatchResult { source_length: 1, destination_length: 3 }
        );
        assert_eq!(
            auto_match_karaoke(&["a", "b", "c", "d", "f", "ro"], " eeろ"),
            KaraokeMatchResult { source_length: 3, destination_length: 2 }
        );
    }

    #[test]
    fn matcher_grouping_and_undo() {
        let mut m = KaraokeMatcher::new();
        let syls: Vec<KaraokeSyllable> = [(100, "1"), (200, "2"), (300, "3")]
            .into_iter()
            .map(|(d, t)| KaraokeSyllable {
                start_time: 0,
                duration: d,
                text: t.to_string(),
                tag_type: "\\k".to_string(),
                ovr_tags: BTreeMap::new(),
            })
            .collect();
        m.set_input_data(syls, "abc".to_string());
        assert!(m.accept_match());
        assert!(m.accept_match());
        assert!(m.accept_match());
        assert!(!m.accept_match());
        assert_eq!(m.get_output_line(), "{\\k10}a{\\k20}b{\\k30}c");
        assert!(m.undo_match());
        assert_eq!(m.get_output_line(), "{\\k10}a{\\k20}b");
    }
}
