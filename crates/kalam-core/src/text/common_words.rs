//! English words that lose their capital in the middle of a sentence. Everything not listed here may be a name.
use super::lexicon::LEXICON;
use std::collections::HashSet;
use std::sync::LazyLock;

/// Small words that are lower case whatever follows: "the New Cairo branch".
const FUNCTION_WORDS: &str = "\
the this that these those there here it its we you he she they them him her his hers our your their my me us \
and but or nor so yet if when while because since although though unless until whereas whether \
in on at by for from with without within of off to into onto about above below under over between among through during \
before after against across along around behind beside besides beyond despite except inside outside near per than toward \
towards via upon \
is are was were be been being am do does did done has have had having can could would should shall might must \
what which who whom whose where why how \
not no yes also just only even still already again then now maybe perhaps please either neither both each every any some \
all another such as";

/// Ordinary words that may also open a name or a title ("Good Friday", "Next Level"), so they keep the capital when the next
/// word has one too.
const ORDINARY_WORDS: &str = "\
a an one two three four five six seven eight nine ten many most more much few less several other others same \
add allow apply approve arrange ask attach avoid bring build buy call cancel change check choose click close come \
compare complete confirm connect consider contact continue copy correct create cut decide delete deliver describe discuss \
download draft drop edit email ensure enter explain fill find finish fix follow forward get give go going got grab handle \
help hold include increase inform install invite issue join keep know launch learn leave let list listen log look looking \
lower made make making mention merge move need needs note open order organize paste pay pick place plan prepare press print \
provide publish pull push put raise reach read receive record reduce refer regarding remember remind remove replace reply \
report request require reschedule reset resolve respond restart return review run save say schedule see select send sent set \
share show sign start stay stop submit suggest summarize switch take talk tell test thank thanks thinking translate try turn \
type understand update upload use used using verify wait want wanted watch work working write \
actually additionally afterwards almost always anyway anything anyone apparently as basically better certainly clearly \
currently definitely different easily especially eventually everyone everything exactly fast finally first firstly \
fortunately frankly fully generally good hopefully however immediately important indeed initially instead kindly last late \
later lately likely literally long mainly meanwhile moreover mostly much nearly never next nobody normally nothing obviously \
often okay ok once otherwise overall personally possibly previously probably quickly quite rather ready really recently \
right second secondly seriously similarly simply slowly slightly someone something sometimes somewhere soon specifically \
sure surely thereafter therefore third thus today together tomorrow tonight too totally twice typically unfortunately \
usually very well whenever wherever yesterday \
amount answer business colleagues customer customers data day days email emails employees everybody example feedback half \
information invoices items lots money month months number our part parts people payment payments price prices problem problems \
product products question questions reason results sales services someone staff thing things time times total users week weeks \
year years hello hi hey dear sorry great nice";

/// "don't", "isn't": the part before the apostrophe is not a word of its own.
const CONTRACTED: &str = "don doesn didn isn aren wasn weren haven hasn hadn won wouldn couldn shouldn mustn needn ain";

struct Words {
    function: HashSet<&'static str>,
    ordinary: HashSet<&'static str>,
    contracted: HashSet<&'static str>,
}

static WORDS: LazyLock<Words> = LazyLock::new(|| {
    let names = |latin: &&str| latin.contains([' ', '-']) || latin.contains(char::is_uppercase);
    let office = LEXICON.iter().map(|(latin, ..)| *latin).filter(|latin| !names(latin));
    Words {
        function: FUNCTION_WORDS.split_whitespace().collect(),
        ordinary: ORDINARY_WORDS.split_whitespace().chain(office).collect(),
        contracted: CONTRACTED.split_whitespace().collect(),
    }
});

/// `word` is lower-cased already; `next` is the word after it, as written.
pub(super) fn is_common_word(word: &str, next: Option<&str>) -> bool {
    let (base, ending) = match word.find(super::chars::is_apostrophe) {
        Some(at) => word.split_at(at),
        None => (word, ""),
    };
    if WORDS.function.contains(base) || (!ending.is_empty() && WORDS.contracted.contains(base)) {
        return true;
    }
    // "A" on its own is a grade or a column.
    let title = next.map_or(word == "a", starts_like_a_name);
    let ordinary = |word: &str| WORDS.ordinary.contains(word);
    (ordinary(base) || base.strip_suffix('s').is_some_and(ordinary)) && !title
}

fn starts_like_a_name(word: &str) -> bool {
    let mut letters = word.chars();
    letters.next().is_some_and(char::is_uppercase) && letters.next().is_some_and(char::is_lowercase)
}
