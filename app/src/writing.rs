//! Writing aids: word-count goals and selection stats, the `:` emoji
//! shortcode picker, insert date/time, and the app's slash-menu rows.
//!
//! Bezel-first: the emoji picker is the editor crate's mention menu
//! (`editor::AppExt::set_mention_source` on `:`) and the slash rows are
//! `editor::slash_defaults` plus app rows installed with
//! `set_slash_items` — no new menu machinery. What lives here is the
//! data (a bundled shortcode dataset), the counting, and the wiring
//! from a slash row back to a registered command.

use std::rc::Rc;

use gpui::{App, Global, WeakEntity};
use ui::icons::glyph;

use crate::app::NotesApp;

/// The running app, for the editor's function-pointer sources and the
/// slash rows' run closures (the `wikilinks.rs` Host pattern).
struct Host(WeakEntity<NotesApp>);

impl Global for Host {}

/// Wire the emoji source and slash rows into the editor. Called from
/// `NotesApp::new`, beside `wikilinks::install`.
pub(crate) fn install(app: WeakEntity<NotesApp>, cx: &mut App) {
    cx.set_global(Host(app));
    editor::AppExt::set_mention_source(cx, ':', emoji_source);
    editor::AppExt::set_slash_items(cx, slash_items());
}

// ---- counting ----------------------------------------------------------

/// Word/character counts for a note body or a selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stats {
    pub(crate) words: usize,
    pub(crate) chars: usize,
}

/// Count `text` the way a writer means it: fenced code is not prose,
/// and a markdown token (`#`, `-`, `>`, `---`) is not a word. A token
/// counts when it carries at least one alphanumeric character, so
/// `hello,` and `[[Note]]` count and `**` does not. Characters are
/// every character, spaces included (Obsidian's status bar).
pub(crate) fn stats(text: &str) -> Stats {
    let mut words = 0;
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        words += line
            .split_whitespace()
            .filter(|token| token.chars().any(char::is_alphanumeric))
            .count();
    }
    Stats {
        words,
        chars: text.chars().count(),
    }
}

/// Reading time at a conventional 200 words per minute, as the status
/// bar spells it. `None` for an empty note.
pub(crate) fn reading_time(words: usize) -> Option<String> {
    if words == 0 {
        return None;
    }
    let minutes = words.div_ceil(200);
    Some(match minutes {
        1 => "~1 min read".to_string(),
        n => format!("~{n} min read"),
    })
}

/// A note's own word goal from its frontmatter: `word-goal: 500`
/// (also `word_goal`, `wordcount-goal`, `goal`). `None` when absent,
/// non-numeric, or zero — the caller falls back to the setting.
pub(crate) fn goal_from_frontmatter(block: Option<&str>) -> Option<u32> {
    crate::properties::parse(block)
        .into_iter()
        .find(|property| {
            matches!(
                property.key.to_ascii_lowercase().as_str(),
                "word-goal" | "word_goal" | "wordcount-goal" | "goal"
            )
        })
        .and_then(|property| property.value.display().trim().parse::<u32>().ok())
        .filter(|goal| *goal > 0)
}

/// Goal progress as `(fraction 0..=1 for the bar, label)`. The label
/// keeps the true percentage past 100; the bar caps.
pub(crate) fn goal_progress(words: usize, goal: u32) -> (f32, String) {
    let percent = if goal == 0 {
        0
    } else {
        (words as u64 * 100 / u64::from(goal)) as usize
    };
    let fraction = if goal == 0 {
        0.0
    } else {
        (words as f32 / goal as f32).min(1.0)
    };
    (fraction, format!("{words}/{goal} · {percent}%"))
}

// ---- date/time ---------------------------------------------------------

pub(crate) const DEFAULT_DATE_FORMAT: &str = "YYYY-MM-DD";
pub(crate) const DEFAULT_TIME_FORMAT: &str = "HH:mm";
pub(crate) const DEFAULT_DATETIME_FORMAT: &str = "YYYY-MM-DD HH:mm";

/// Render an insert format (moment-style, like templates and periodic
/// notes); an empty setting means the default for that command.
pub(crate) fn format_insert(now: chrono::NaiveDateTime, format: &str, fallback: &str) -> String {
    let format = if format.trim().is_empty() {
        fallback
    } else {
        format
    };
    crate::templates::format_moment(now, format)
}

// ---- emoji -------------------------------------------------------------

/// One bundled shortcode: GitHub-style name, the glyph, and extra
/// search words.
pub(crate) struct Emoji {
    pub(crate) name: &'static str,
    pub(crate) glyph: &'static str,
    pub(crate) keywords: &'static str,
}

const fn e(name: &'static str, glyph: &'static str, keywords: &'static str) -> Emoji {
    Emoji {
        name,
        glyph,
        keywords,
    }
}

/// The bundled dataset: the shortcodes notes actually use — faces,
/// gestures, symbols, status, and the work vocabulary — rather than
/// all ~3,700 Unicode emoji. Search matches name and keywords.
pub(crate) const EMOJI: &[Emoji] = &[
    // Faces
    e("grinning", "😀", "smile happy face"),
    e("smiley", "😃", "smile happy"),
    e("smile", "😄", "happy joy"),
    e("grin", "😁", "happy teeth"),
    e("laughing", "😆", "lol haha"),
    e("sweat_smile", "😅", "relief phew"),
    e("joy", "😂", "laugh tears lol"),
    e("rofl", "🤣", "laugh rolling"),
    e("wink", "😉", "flirt"),
    e("blush", "😊", "happy shy"),
    e("innocent", "😇", "angel halo"),
    e("slightly_smiling_face", "🙂", "smile"),
    e("upside_down_face", "🙃", "silly sarcasm"),
    e("relaxed", "☺️", "smile calm"),
    e("yum", "😋", "tasty delicious"),
    e("relieved", "😌", "calm"),
    e("heart_eyes", "😍", "love crush"),
    e("kissing_heart", "😘", "kiss love"),
    e("sunglasses", "😎", "cool"),
    e("smirk", "😏", "smug"),
    e("neutral_face", "😐", "meh blank"),
    e("expressionless", "😑", "blank"),
    e("unamused", "😒", "annoyed"),
    e("roll_eyes", "🙄", "eyeroll whatever"),
    e("grimacing", "😬", "awkward teeth"),
    e("thinking", "🤔", "hmm ponder"),
    e("shushing_face", "🤫", "quiet secret"),
    e("zipper_mouth_face", "🤐", "secret silent"),
    e("raised_eyebrow", "🤨", "skeptical suspicious"),
    e("nerd_face", "🤓", "geek glasses"),
    e("exploding_head", "🤯", "mind blown shocked"),
    e("cowboy_hat_face", "🤠", "cowboy"),
    e("partying_face", "🥳", "party celebrate birthday"),
    e("sleeping", "😴", "sleep tired zzz"),
    e("sleepy", "😪", "tired"),
    e("drooling_face", "🤤", "drool"),
    e("mask", "😷", "sick doctor"),
    e("face_with_thermometer", "🤒", "sick ill fever"),
    e("nauseated_face", "🤢", "sick green"),
    e("sneezing_face", "🤧", "sick sneeze"),
    e("hot_face", "🥵", "hot heat"),
    e("cold_face", "🥶", "cold freezing"),
    e("dizzy_face", "😵", "dizzy dead"),
    e("confused", "😕", "puzzled"),
    e("worried", "😟", "concern"),
    e("slightly_frowning_face", "🙁", "sad"),
    e("frowning_face", "☹️", "sad"),
    e("open_mouth", "😮", "surprised wow"),
    e("hushed", "😯", "surprised"),
    e("astonished", "😲", "shocked"),
    e("flushed", "😳", "embarrassed blush"),
    e("pleading_face", "🥺", "puppy eyes please"),
    e("frowning", "😦", "sad"),
    e("anguished", "😧", "pain"),
    e("fearful", "😨", "scared"),
    e("cold_sweat", "😰", "anxious nervous"),
    e("disappointed_relieved", "😥", "sad relief"),
    e("cry", "😢", "sad tear"),
    e("sob", "😭", "crying tears sad"),
    e("scream", "😱", "scared horror"),
    e("persevere", "😣", "struggle"),
    e("disappointed", "😞", "sad letdown"),
    e("sweat", "😓", "tired downcast"),
    e("weary", "😩", "tired fed up"),
    e("tired_face", "😫", "exhausted"),
    e("yawning_face", "🥱", "bored tired"),
    e("triumph", "😤", "proud steam"),
    e("rage", "😡", "angry mad"),
    e("angry", "😠", "mad"),
    e("cursing_face", "🤬", "swear angry"),
    e("smiling_imp", "😈", "devil evil"),
    e("imp", "👿", "devil angry"),
    e("skull", "💀", "dead death"),
    e("poop", "💩", "shit crap"),
    e("clown_face", "🤡", "clown"),
    e("japanese_ogre", "👹", "monster"),
    e("ghost", "👻", "boo halloween"),
    e("alien", "👽", "ufo space"),
    e("robot", "🤖", "bot machine"),
    e("smiley_cat", "😺", "cat smile"),
    e("heart_eyes_cat", "😻", "cat love"),
    e("see_no_evil", "🙈", "monkey hide"),
    e("hear_no_evil", "🙉", "monkey"),
    e("speak_no_evil", "🙊", "monkey"),
    // Gestures and people
    e("wave", "👋", "hello hi bye hand"),
    e("raised_hand", "✋", "stop hand"),
    e("vulcan_salute", "🖖", "spock star trek"),
    e("ok_hand", "👌", "ok perfect"),
    e("pinched_fingers", "🤌", "italian chef kiss"),
    e("pinching_hand", "🤏", "small little"),
    e("v", "✌️", "victory peace"),
    e("crossed_fingers", "🤞", "luck hope"),
    e("love_you_gesture", "🤟", "ily"),
    e("metal", "🤘", "rock horns"),
    e("call_me_hand", "🤙", "shaka"),
    e("point_left", "👈", "left finger"),
    e("point_right", "👉", "right finger"),
    e("point_up_2", "👆", "up finger"),
    e("point_down", "👇", "down finger"),
    e("point_up", "☝️", "up one"),
    e("+1", "👍", "thumbsup yes approve like"),
    e("thumbsup", "👍", "yes approve like"),
    e("-1", "👎", "thumbsdown no disapprove"),
    e("thumbsdown", "👎", "no disapprove"),
    e("fist", "✊", "punch power"),
    e("facepunch", "👊", "punch fist bump"),
    e("clap", "👏", "applause bravo"),
    e("raised_hands", "🙌", "celebrate praise"),
    e("open_hands", "👐", "hug jazz"),
    e("palms_up_together", "🤲", "prayer offer"),
    e("handshake", "🤝", "deal agree"),
    e("pray", "🙏", "thanks please prayer"),
    e("writing_hand", "✍️", "write pen"),
    e("nail_care", "💅", "nails polish"),
    e("muscle", "💪", "strong flex arm"),
    e("eyes", "👀", "look see watch"),
    e("eye", "👁️", "look see"),
    e("brain", "🧠", "mind think"),
    e("shrug", "🤷", "dunno whatever"),
    e("facepalm", "🤦", "oh no doh"),
    e("bow", "🙇", "sorry respect"),
    e("walking", "🚶", "walk person"),
    e("runner", "🏃", "run running"),
    e("dancer", "💃", "dance woman"),
    e("man_dancing", "🕺", "dance man"),
    e("couple", "👫", "pair love"),
    e("family", "👪", "parents kids"),
    e("bust_in_silhouette", "👤", "person user profile"),
    e("busts_in_silhouette", "👥", "people users group"),
    e("speech_balloon", "💬", "chat comment talk"),
    e("thought_balloon", "💭", "think idea"),
    e("zzz", "💤", "sleep snore"),
    // Hearts and symbols
    e("heart", "❤️", "love red"),
    e("orange_heart", "🧡", "love"),
    e("yellow_heart", "💛", "love"),
    e("green_heart", "💚", "love"),
    e("blue_heart", "💙", "love"),
    e("purple_heart", "💜", "love"),
    e("black_heart", "🖤", "love dark"),
    e("white_heart", "🤍", "love"),
    e("broken_heart", "💔", "sad breakup"),
    e("two_hearts", "💕", "love"),
    e("sparkling_heart", "💖", "love"),
    e("heartbeat", "💓", "love pulse"),
    e("cupid", "💘", "love arrow"),
    e("kiss", "💋", "lips love"),
    e("100", "💯", "perfect score hundred"),
    e("anger", "💢", "mad vein"),
    e("boom", "💥", "explosion collision"),
    e("dizzy", "💫", "star swirl"),
    e("sweat_drops", "💦", "water splash"),
    e("dash", "💨", "wind fast run"),
    e("hole", "🕳️", "pit"),
    e("bomb", "💣", "explode"),
    // Status and markers (the note-taking vocabulary)
    e("white_check_mark", "✅", "done yes ok check complete"),
    e("heavy_check_mark", "✔️", "done yes check"),
    e("ballot_box_with_check", "☑️", "done check box"),
    e("x", "❌", "no wrong cross fail"),
    e("negative_squared_cross_mark", "❎", "no cross"),
    e("warning", "⚠️", "alert caution danger"),
    e("no_entry", "⛔", "stop forbidden"),
    e("no_entry_sign", "🚫", "forbidden prohibited"),
    e("question", "❓", "help ask"),
    e("grey_question", "❔", "ask"),
    e("exclamation", "❗", "important alert"),
    e("grey_exclamation", "❕", "alert"),
    e("bangbang", "‼️", "important"),
    e("interrobang", "⁉️", "what"),
    e("information_source", "ℹ️", "info"),
    e("recycle", "♻️", "reuse green"),
    e("arrow_right", "➡️", "right next"),
    e("arrow_left", "⬅️", "left back"),
    e("arrow_up", "⬆️", "up"),
    e("arrow_down", "⬇️", "down"),
    e("arrow_upper_right", "↗️", "up right trend"),
    e("arrow_lower_right", "↘️", "down right"),
    e("left_right_arrow", "↔️", "both ways"),
    e("arrow_up_down", "↕️", "vertical"),
    e("arrows_counterclockwise", "🔄", "refresh sync reload"),
    e("back", "🔙", "return"),
    e("soon", "🔜", "coming"),
    e("top", "🔝", "up"),
    e("end", "🔚", "finish"),
    e("on", "🔛", "on"),
    e("radio_button", "🔘", "option"),
    e("white_circle", "⚪", "circle empty"),
    e("black_circle", "⚫", "circle"),
    e("red_circle", "🔴", "red record"),
    e("orange_circle", "🟠", "orange"),
    e("yellow_circle", "🟡", "yellow"),
    e("green_circle", "🟢", "green online"),
    e("blue_circle", "🔵", "blue"),
    e("purple_circle", "🟣", "purple"),
    e("brown_circle", "🟤", "brown"),
    e("star", "⭐", "favorite rating"),
    e("star2", "🌟", "glowing favorite"),
    e("sparkles", "✨", "magic shiny new"),
    e("zap", "⚡", "lightning fast power"),
    e("fire", "🔥", "hot lit flame"),
    e("tada", "🎉", "party celebrate confetti"),
    e("confetti_ball", "🎊", "party celebrate"),
    e("balloon", "🎈", "party birthday"),
    e("gift", "🎁", "present birthday"),
    e("trophy", "🏆", "win award champion"),
    e("medal", "🏅", "award win"),
    e("first_place_medal", "🥇", "gold win"),
    e("second_place_medal", "🥈", "silver"),
    e("third_place_medal", "🥉", "bronze"),
    e("crown", "👑", "king queen royal"),
    e("gem", "💎", "diamond jewel"),
    e("bulb", "💡", "idea light"),
    e("bell", "🔔", "notification ring alert"),
    e("no_bell", "🔕", "mute silent"),
    e("mega", "📣", "announce megaphone"),
    e("loudspeaker", "📢", "announce"),
    e("pushpin", "📌", "pin tack"),
    e("round_pushpin", "📍", "pin location"),
    e("bookmark", "🔖", "save mark"),
    e("label", "🏷️", "tag price"),
    e("link", "🔗", "url chain"),
    e("paperclip", "📎", "attach clip"),
    e("scissors", "✂️", "cut"),
    e("lock", "🔒", "secure private locked"),
    e("unlock", "🔓", "open unlocked"),
    e("key", "🔑", "password access"),
    e("old_key", "🗝️", "key vintage"),
    e("hammer", "🔨", "tool build"),
    e("wrench", "🔧", "tool fix settings"),
    e("gear", "⚙️", "settings config cog"),
    e("hammer_and_wrench", "🛠️", "tools build fix"),
    e("pick", "⛏️", "mine tool"),
    e("nut_and_bolt", "🔩", "tool"),
    e("mag", "🔍", "search magnify find"),
    e("mag_right", "🔎", "search find"),
    e("microscope", "🔬", "science lab research"),
    e("telescope", "🔭", "astronomy space"),
    e("satellite", "🛰️", "space orbit"),
    e("rocket", "🚀", "launch ship space fast"),
    e("airplane", "✈️", "flight travel fly"),
    e("car", "🚗", "drive auto"),
    e("bike", "🚲", "bicycle cycle"),
    e("train", "🚆", "rail travel"),
    e("ship", "🚢", "boat sea"),
    e("anchor", "⚓", "ship sea"),
    e("construction", "🚧", "wip work in progress barrier"),
    e("hourglass", "⌛", "time wait sand"),
    e("hourglass_flowing_sand", "⏳", "time wait loading"),
    e("watch", "⌚", "time wrist"),
    e("alarm_clock", "⏰", "time wake alarm"),
    e("stopwatch", "⏱️", "time timer"),
    e("timer_clock", "⏲️", "time timer"),
    e("clock", "🕐", "time one oclock"),
    e("calendar", "📅", "date schedule day"),
    e("date", "📆", "calendar schedule"),
    e("spiral_calendar", "🗓️", "calendar schedule"),
    // Writing and work
    e("memo", "📝", "note write pencil todo"),
    e("pencil", "✏️", "write edit"),
    e("pencil2", "✏️", "write edit"),
    e("pen", "🖊️", "write ink"),
    e("fountain_pen", "🖋️", "write ink"),
    e("paintbrush", "🖌️", "paint art"),
    e("crayon", "🖍️", "draw color"),
    e("notebook", "📓", "notes journal"),
    e("notebook_with_decorative_cover", "📔", "notes journal"),
    e("ledger", "📒", "accounts book"),
    e("page_with_curl", "📃", "document page"),
    e("page_facing_up", "📄", "document page file"),
    e("newspaper", "📰", "news press"),
    e("bookmark_tabs", "📑", "tabs pages"),
    e("bar_chart", "📊", "chart stats graph data"),
    e("chart_with_upwards_trend", "📈", "growth chart increase"),
    e("chart_with_downwards_trend", "📉", "decline chart decrease"),
    e("clipboard", "📋", "list tasks board"),
    e("card_index", "📇", "index contacts"),
    e("file_folder", "📁", "folder files"),
    e("open_file_folder", "📂", "folder open files"),
    e("card_index_dividers", "🗂️", "dividers organize"),
    e("file_cabinet", "🗄️", "archive files"),
    e("wastebasket", "🗑️", "trash delete bin"),
    e("package", "📦", "box parcel ship"),
    e("inbox_tray", "📥", "inbox receive"),
    e("outbox_tray", "📤", "outbox send"),
    e("email", "✉️", "mail envelope message"),
    e("e-mail", "📧", "mail message"),
    e("inbox", "📨", "mail incoming"),
    e("mailbox", "📫", "mail post"),
    e("postbox", "📮", "mail post"),
    e("books", "📚", "library reading study"),
    e("book", "📖", "open reading"),
    e("closed_book", "📕", "red book"),
    e("green_book", "📗", "book"),
    e("blue_book", "📘", "book"),
    e("orange_book", "📙", "book"),
    e("bookmark_book", "🔖", "save"),
    e("scroll", "📜", "paper ancient"),
    e("computer", "💻", "laptop code work"),
    e("desktop_computer", "🖥️", "monitor pc"),
    e("keyboard", "⌨️", "type keys"),
    e("mouse", "🖱️", "click computer"),
    e("iphone", "📱", "phone mobile"),
    e("phone", "☎️", "telephone call"),
    e("telephone_receiver", "📞", "call phone"),
    e("camera", "📷", "photo picture"),
    e("video_camera", "📹", "video record"),
    e("movie_camera", "🎥", "film video"),
    e("tv", "📺", "television watch"),
    e("radio", "📻", "music broadcast"),
    e("headphones", "🎧", "music audio listen"),
    e("microphone", "🎤", "mic sing record"),
    e("musical_note", "🎵", "music song"),
    e("notes", "🎶", "music song"),
    e("guitar", "🎸", "music instrument"),
    e("art", "🎨", "paint palette design"),
    e("performing_arts", "🎭", "theater masks drama"),
    e("ticket", "🎫", "event admission"),
    e("circus_tent", "🎪", "circus"),
    e("video_game", "🎮", "game controller play"),
    e("game_die", "🎲", "dice random game"),
    e("dart", "🎯", "target goal bullseye"),
    e("slot_machine", "🎰", "casino gamble"),
    e("jigsaw", "🧩", "puzzle piece"),
    e("teddy_bear", "🧸", "toy cute"),
    e("moneybag", "💰", "money rich cash"),
    e("dollar", "💵", "money cash bill"),
    e("credit_card", "💳", "pay card"),
    e("chart", "💹", "yen growth market"),
    e("balance_scale", "⚖️", "justice law weigh"),
    e("test_tube", "🧪", "science experiment lab"),
    e("petri_dish", "🧫", "science lab biology"),
    e("dna", "🧬", "genetics biology"),
    e("pill", "💊", "medicine drug health"),
    e("syringe", "💉", "medicine vaccine shot"),
    e("stethoscope", "🩺", "doctor health"),
    e("door", "🚪", "enter exit"),
    e("bed", "🛏️", "sleep hotel"),
    e("couch_and_lamp", "🛋️", "sofa living"),
    e("toilet", "🚽", "bathroom wc"),
    e("shower", "🚿", "bath wash"),
    e("bathtub", "🛁", "bath"),
    // Nature, food, weather
    e("sunny", "☀️", "sun weather clear"),
    e("partly_sunny", "⛅", "cloud sun weather"),
    e("cloud", "☁️", "weather overcast"),
    e("rain_cloud", "🌧️", "rain weather"),
    e("thunder_cloud_and_rain", "⛈️", "storm thunder rain"),
    e("snowflake", "❄️", "snow winter cold"),
    e("snowman", "⛄", "winter snow"),
    e("umbrella", "☂️", "rain weather"),
    e("rainbow", "🌈", "color weather pride"),
    e("ocean", "🌊", "wave sea water"),
    e("earth_americas", "🌎", "world globe"),
    e("earth_africa", "🌍", "world globe"),
    e("earth_asia", "🌏", "world globe"),
    e("globe_with_meridians", "🌐", "world web internet"),
    e("moon", "🌙", "night crescent"),
    e("full_moon", "🌕", "night moon"),
    e("new_moon", "🌑", "night dark"),
    e("seedling", "🌱", "plant grow sprout new"),
    e("herb", "🌿", "plant leaf green"),
    e("leaves", "🍃", "leaf wind nature"),
    e("fallen_leaf", "🍂", "autumn fall leaf"),
    e("maple_leaf", "🍁", "autumn fall canada"),
    e("mushroom", "🍄", "fungus"),
    e("cactus", "🌵", "desert plant"),
    e("palm_tree", "🌴", "tropical beach"),
    e("evergreen_tree", "🌲", "pine forest tree"),
    e("deciduous_tree", "🌳", "tree nature"),
    e("tulip", "🌷", "flower spring"),
    e("rose", "🌹", "flower love"),
    e("sunflower", "🌻", "flower sun"),
    e("cherry_blossom", "🌸", "flower sakura spring"),
    e("hibiscus", "🌺", "flower"),
    e("apple", "🍎", "fruit red"),
    e("green_apple", "🍏", "fruit"),
    e("banana", "🍌", "fruit"),
    e("grapes", "🍇", "fruit wine"),
    e("strawberry", "🍓", "fruit berry"),
    e("cherries", "🍒", "fruit"),
    e("peach", "🍑", "fruit"),
    e("lemon", "🍋", "fruit sour citrus"),
    e("pineapple", "🍍", "fruit tropical"),
    e("avocado", "🥑", "fruit green"),
    e("tomato", "🍅", "vegetable fruit"),
    e("carrot", "🥕", "vegetable"),
    e("corn", "🌽", "vegetable"),
    e("pizza", "🍕", "food slice"),
    e("hamburger", "🍔", "burger food"),
    e("fries", "🍟", "food potato"),
    e("taco", "🌮", "food mexican"),
    e("burrito", "🌯", "food mexican wrap"),
    e("ramen", "🍜", "noodles soup food"),
    e("sushi", "🍣", "food japanese fish"),
    e("cake", "🍰", "dessert sweet slice"),
    e("birthday", "🎂", "cake party"),
    e("cookie", "🍪", "dessert sweet"),
    e("chocolate_bar", "🍫", "candy sweet"),
    e("candy", "🍬", "sweet"),
    e("coffee", "☕", "cafe drink hot"),
    e("tea", "🍵", "drink green"),
    e("beer", "🍺", "drink alcohol"),
    e("beers", "🍻", "cheers drink"),
    e("wine_glass", "🍷", "drink alcohol"),
    e("cocktail", "🍸", "drink martini"),
    e("champagne", "🍾", "celebrate drink bottle"),
    e("dog", "🐶", "pet puppy animal"),
    e("cat", "🐱", "pet kitten animal"),
    e("mouse_face", "🐭", "animal"),
    e("hamster", "🐹", "pet animal"),
    e("rabbit", "🐰", "bunny animal"),
    e("fox_face", "🦊", "fox animal"),
    e("bear", "🐻", "animal"),
    e("panda_face", "🐼", "panda animal"),
    e("koala", "🐨", "animal australia"),
    e("tiger", "🐯", "animal cat"),
    e("lion", "🦁", "animal king"),
    e("cow", "🐮", "animal farm"),
    e("pig", "🐷", "animal farm"),
    e("frog", "🐸", "animal"),
    e("monkey_face", "🐵", "animal"),
    e("chicken", "🐔", "animal bird farm"),
    e("penguin", "🐧", "animal bird cold"),
    e("bird", "🐦", "animal"),
    e("owl", "🦉", "bird wise night"),
    e("bat", "🦇", "animal night"),
    e("wolf", "🐺", "animal dog"),
    e("horse", "🐴", "animal"),
    e("unicorn", "🦄", "magic horse"),
    e("bee", "🐝", "honey insect"),
    e("bug", "🐛", "insect caterpillar"),
    e("butterfly", "🦋", "insect"),
    e("snail", "🐌", "slow animal"),
    e("octopus", "🐙", "sea animal"),
    e("fish", "🐟", "sea animal"),
    e("whale", "🐳", "sea animal"),
    e("dolphin", "🐬", "sea animal"),
    e("turtle", "🐢", "slow animal"),
    e("snake", "🐍", "animal reptile"),
    e("dragon", "🐉", "myth animal"),
    e("elephant", "🐘", "animal big"),
    e("paw_prints", "🐾", "pet animal tracks"),
    // Activities and places
    e("soccer", "⚽", "football sport ball"),
    e("basketball", "🏀", "sport ball"),
    e("football", "🏈", "american sport ball"),
    e("baseball", "⚾", "sport ball"),
    e("tennis", "🎾", "sport ball"),
    e("golf", "⛳", "sport flag hole"),
    e("swimmer", "🏊", "swim pool sport"),
    e("surfer", "🏄", "surf wave sport"),
    e("ski", "🎿", "snow winter sport"),
    e("fishing_pole_and_fish", "🎣", "fish hobby"),
    e("house", "🏠", "home building"),
    e("office", "🏢", "building work"),
    e("hospital", "🏥", "medical building"),
    e("school", "🏫", "education building"),
    e("hotel", "🏨", "building travel"),
    e("tent", "⛺", "camp outdoors"),
    e("mountain", "⛰️", "peak nature hike"),
    e("beach_umbrella", "🏖️", "beach vacation"),
    e("desert_island", "🏝️", "island beach"),
    e("city_sunset", "🌇", "city evening"),
    e("bridge_at_night", "🌉", "bridge night"),
    e("milky_way", "🌌", "stars galaxy night"),
    e("shooting_star", "🌠", "star wish night"),
    e("fireworks", "🎆", "celebrate night"),
    e("sparkler", "🎇", "celebrate night"),
];

/// How many rows the picker shows; the menu card is a glance, not a
/// catalogue, and typing narrows it.
const EMOJI_LIMIT: usize = 10;

/// Ranked matches for `query` (the text after `:`): exact name, then
/// name prefix, then name substring, then keyword. An empty query
/// offers the everyday set. Case-insensitive; `-` and spaces read as
/// `_`, so `:white check` finds `white_check_mark`… except a space
/// closes the mention menu, so in practice `:white-check` does.
pub(crate) fn search_emoji(query: &str) -> Vec<&'static Emoji> {
    let query = query.trim().to_ascii_lowercase().replace('-', "_");
    if query.is_empty() {
        return [
            "smile",
            "joy",
            "heart",
            "thumbsup",
            "tada",
            "rocket",
            "fire",
            "sparkles",
            "white_check_mark",
            "thinking",
        ]
        .iter()
        .filter_map(|name| EMOJI.iter().find(|emoji| emoji.name == *name))
        .collect();
    }
    let mut ranked: Vec<(u8, usize, &'static Emoji)> = EMOJI
        .iter()
        .enumerate()
        .filter_map(|(ix, emoji)| {
            let rank = if emoji.name == query {
                0
            } else if emoji.name.starts_with(&query) {
                1
            } else if emoji.name.contains(&query) {
                2
            } else if emoji.keywords.split_whitespace().any(|word| word == query) {
                3
            } else if emoji.keywords.contains(&query) {
                4
            } else {
                return None;
            };
            Some((rank, ix, emoji))
        })
        .collect();
    ranked.sort_by_key(|(rank, ix, _)| (*rank, *ix));
    ranked
        .into_iter()
        .take(EMOJI_LIMIT)
        .map(|(_, _, emoji)| emoji)
        .collect()
}

/// The editor's `:` source. Asked at paint; answers empty while the
/// picker is switched off in Settings → Editor.
fn emoji_source(query: &str, cx: &App) -> Vec<editor::Mention> {
    let enabled = cx
        .try_global::<Host>()
        .and_then(|host| {
            host.0
                .read_with(cx, |app, _| app.settings().emoji_picker_enabled)
                .ok()
        })
        .unwrap_or(true);
    if !enabled {
        return Vec::new();
    }
    // Shortcode characters only: a query with punctuation in it is
    // prose that happens to follow a colon (`12:30`, `note: [x]`),
    // not a shortcode being typed.
    if !query
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'))
    {
        return Vec::new();
    }
    search_emoji(query)
        .into_iter()
        .map(|emoji| editor::Mention {
            icon: None,
            label: format!("{} :{}:", emoji.glyph, emoji.name).into(),
            description: Some(emoji.keywords.into()),
            insertion: editor::MentionInsertion::Text(emoji.glyph.to_string()),
        })
        .collect()
}

// ---- slash rows --------------------------------------------------------

/// A slash row that runs a registered command on the app (the row's
/// `/query` is already gone from the block when this fires).
fn command_row(
    label: &'static str,
    icon: &'static [u8],
    command: &'static str,
) -> editor::SlashItem {
    editor::SlashItem::Row(editor::SlashRow {
        label: label.into(),
        icon: Some(icon.into()),
        action: editor::SlashAction::Run(Rc::new(move |_at, window, cx| {
            let host = cx.try_global::<Host>().map(|host| host.0.clone());
            if let Some(host) = host {
                let _ = host.update(cx, |app, cx| app.run_command(command, window, cx));
            }
        })),
    })
}

/// The slash menu's full set: the editor's blocks and callouts, the
/// heading levels its defaults stop short of, then the app inserts
/// (template, date/time, emoji, footnote, link/embed, query fences)
/// and the note commands a writer reaches for mid-sentence. Every
/// app row dispatches a registered command, so the palette, hotkeys,
/// and slash menu can never drift apart.
pub(crate) fn slash_items() -> Vec<editor::SlashItem> {
    use markdown::{BlockKind, Text};
    let mut items = vec![editor::SlashItem::Heading("Blocks".into())];
    items.extend(editor::slash_defaults());
    for level in 4..=6 {
        items.push(editor::SlashItem::Row(editor::SlashRow {
            label: format!("Heading {level}").into(),
            icon: Some(glyph::Type.into()),
            action: editor::SlashAction::Block(BlockKind::Heading {
                level,
                text: Text::default(),
            }),
        }));
    }
    items.push(editor::SlashItem::Heading("Insert".into()));
    items.extend([
        command_row("Insert template", glyph::CopyPlus, "insert-template"),
        command_row("Insert date", glyph::CalendarDays, "insert-date"),
        command_row("Insert time", glyph::Clock, "insert-time"),
        command_row("Insert date and time", glyph::Clock, "insert-datetime"),
        command_row("Insert emoji", glyph::Sparkles, "insert-emoji"),
        command_row("Footnote", glyph::BookOpen, "insert-footnote"),
        command_row("Wikilink", glyph::Link2, "insert-wikilink"),
        command_row("Embed", glyph::Image, "insert-embed"),
        command_row("Mermaid diagram", glyph::GitGraph, "insert-mermaid"),
        command_row("Dataview query", glyph::Table, "insert-dataview-query"),
        command_row("Tasks query", glyph::ListTodo, "insert-tasks-query"),
        command_row("Chart block", glyph::ChartColumn, "insert-chart-block"),
        command_row("Create task", glyph::ListTodo, "create-task"),
        command_row("Daily note", glyph::CalendarDays, "daily-note"),
        command_row("Word count", glyph::Type, "show-word-count"),
    ]);
    items
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn counts_prose_not_markdown_or_code() {
        let text = "# Title here\n\nHello, **bold** world — [[Note]]!\n\n- one\n- two\n\n```rust\nlet many words in code;\n```\n\n---\n";
        let counted = stats(text);
        // Title here / Hello, bold world Note / one / two.
        assert_eq!(counted.words, 8, "{counted:?}");
        assert_eq!(counted.chars, text.chars().count());
        assert_eq!(stats("").words, 0);
        assert_eq!(stats("— *** >").words, 0);
    }

    #[test]
    fn reading_time_rounds_up() {
        assert_eq!(reading_time(0), None);
        assert_eq!(reading_time(1).as_deref(), Some("~1 min read"));
        assert_eq!(reading_time(200).as_deref(), Some("~1 min read"));
        assert_eq!(reading_time(201).as_deref(), Some("~2 min read"));
        assert_eq!(reading_time(2000).as_deref(), Some("~10 min read"));
    }

    #[test]
    fn goal_comes_from_frontmatter() {
        assert_eq!(
            goal_from_frontmatter(Some("---\ntitle: Draft\nword-goal: 500\n---\n")),
            Some(500)
        );
        assert_eq!(
            goal_from_frontmatter(Some("---\ngoal: \"750\"\n---\n")),
            Some(750)
        );
        assert_eq!(
            goal_from_frontmatter(Some("---\nword-goal: 0\n---\n")),
            None
        );
        assert_eq!(
            goal_from_frontmatter(Some("---\nword-goal: soon\n---\n")),
            None
        );
        assert_eq!(goal_from_frontmatter(None), None);
        let (fraction, label) = goal_progress(250, 500);
        assert!((fraction - 0.5).abs() < f32::EPSILON);
        assert_eq!(label, "250/500 · 50%");
        let (fraction, label) = goal_progress(600, 500);
        assert!((fraction - 1.0).abs() < f32::EPSILON);
        assert_eq!(label, "600/500 · 120%");
    }

    #[test]
    fn emoji_search_ranks_exact_then_prefix_then_keyword() {
        assert_eq!(search_emoji("rocket")[0].glyph, "🚀");
        assert_eq!(search_emoji("roc")[0].name, "rocket");
        assert_eq!(search_emoji("white-check")[0].name, "white_check_mark");
        assert!(search_emoji("celebrate").iter().any(|e| e.name == "tada"));
        assert!(search_emoji("zzzzqq").is_empty());
        assert_eq!(search_emoji("").len(), EMOJI_LIMIT);
        assert!(search_emoji("s").len() <= EMOJI_LIMIT);
        // Names are unique and every glyph is non-empty: a duplicate
        // shortcode would make one of the pair unreachable by typing.
        let mut names = std::collections::HashSet::new();
        for emoji in EMOJI {
            assert!(names.insert(emoji.name), "duplicate :{}:", emoji.name);
            assert!(!emoji.glyph.is_empty());
        }
        assert!(EMOJI.len() >= 300, "dataset shrank: {}", EMOJI.len());
    }

    #[test]
    fn insert_format_falls_back_when_empty() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 22)
            .and_then(|date| date.and_hms_opt(2, 30, 0));
        let Some(now) = now else {
            panic!("fixed date must exist");
        };
        assert_eq!(format_insert(now, "", DEFAULT_DATE_FORMAT), "2026-12-22");
        assert_eq!(format_insert(now, "  ", DEFAULT_TIME_FORMAT), "02:30");
        assert_eq!(
            format_insert(now, "DD MMM YYYY", DEFAULT_DATE_FORMAT),
            "22 Dec 2026"
        );
    }

    #[test]
    fn slash_items_cover_blocks_callouts_and_inserts() {
        let labels: Vec<String> = slash_items()
            .iter()
            .map(|item| match item {
                editor::SlashItem::Heading(label) => label.to_string(),
                editor::SlashItem::Row(row) => row.label.to_string(),
                editor::SlashItem::Group { label, rows, .. } => {
                    format!("{label}:{}", rows.len())
                }
            })
            .collect();
        for expected in [
            "Blocks",
            "Text",
            "Heading 1",
            "Heading 6",
            "Task",
            "Table",
            "Divider",
            "Insert",
            "Insert template",
            "Insert date",
            "Insert time",
            "Insert emoji",
            "Footnote",
            "Mermaid diagram",
            "Dataview query",
            "Tasks query",
        ] {
            assert!(
                labels.iter().any(|label| label == expected),
                "missing {expected}: {labels:?}"
            );
        }
        // The callout group rides along with every Obsidian type.
        assert!(
            labels.iter().any(|label| label.starts_with("Quote:")),
            "{labels:?}"
        );
    }
}
