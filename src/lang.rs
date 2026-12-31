//! Everything yagura itself says in its window, its notifications and (on
//! macOS) its menu, in each of its languages. A text without one of its
//! translations does not compile: `Lang::pick` takes one for every language.
//!
//! The log and standard error are not here. They are in English only, so that
//! whoever reads a bug report can read them. What is wrong with the settings file
//! goes to the log too, always as `Lang::En`.

use std::time::Duration;

use crate::agent::State;
use crate::status::Kind;
use crate::config::Message;
use crate::drag::Refusal;
use crate::incoming::Unfit;
use crate::keys::Key;
use crate::news::{Deed, Topic};
use crate::pane::Toward;
use crate::shortcuts::Os;
use crate::title;
use crate::toml::{Problem, Type, Wanted, What};
use crate::update::{ByHand, Failure, Mode, News, Setting};

/// The most characters shown of a name or a value from the settings file.
const MAX_QUOTED: usize = 40;

/// Keys, and what they do right now.
pub type Hints = Vec<(&'static str, &'static str)>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Ja,
}

/// What a click or a key is about to close, by its title.
pub enum Closing<'a> {
    Tab(&'a str),
    Pane(&'a str),
    Window,
    /// The window too, but yagura comes back.
    Restart,
}

impl Lang {
    /// What `[ui] language` can be.
    pub const SETTINGS: [&str; 3] = ["auto", "en", "ja"];

    /// `setting` is `[ui] language`. Anything but the name of a language means
    /// "auto": the language of the OS, whose locale is `os` ("ja", "ja-JP").
    pub fn new(setting: &str, os: &str) -> Self {
        let os = os.split(['-', '_', '.']).next().unwrap_or_default();
        match setting {
            "en" => Self::En,
            "ja" => Self::Ja,
            _ if os.eq_ignore_ascii_case("ja") => Self::Ja,
            _ => Self::En,
        }
    }

    fn pick<T>(self, en: T, ja: T) -> T {
        match self {
            Self::En => en,
            Self::Ja => ja,
        }
    }

    pub fn new_tab(self) -> &'static str {
        self.pick("New tab", "新規タブ")
    }

    /// On the buttons that put the tabs somewhere else: at the top of the window,
    /// and from there back in the sidebar.
    pub fn tabs_at_top(self) -> &'static str {
        self.pick("Tabs on top", "タブを上に")
    }

    pub fn tabs_in_sidebar(self) -> &'static str {
        self.pick("Sidebar", "サイドバー")
    }

    /// In front of what is typed to search the scrollback.
    pub fn search(self) -> &'static str {
        self.pick("Search:", "検索:")
    }

    /// In front of what is typed to find a tab.
    pub fn find_tab(self) -> &'static str {
        self.pick("Find tab", "タブ検索")
    }

    /// The same for the list of shells.
    pub fn shell(self) -> &'static str {
        self.pick("Shell", "シェル")
    }

    /// The question before something is closed that still runs programs.
    /// `running` has their names, at least one. `comes_back`: what is open will be there
    /// again the next time.
    pub fn confirm_close(self, running: &[String], closing: Closing, comes_back: bool) -> String {
        let name = running.first().map_or("", String::as_str);
        let running = match running.len() {
            0 | 1 => self.pick(format!("“{name}” is running."), format!("「{name}」が実行中です。")),
            n => {
                let others = if n == 2 { "1 other process" } else { &format!("{} other processes", n - 1) };
                self.pick(
                    format!("“{name}” and {others} are running."),
                    format!("「{name}」など{n}件のプロセスが実行中です。"),
                )
            }
        };
        let next_time = match comes_back {
            true => self.pick(
                " Your tabs and folders will be there again the next time.",
                "次に開くと、タブとフォルダは戻ります。",
            ),
            false => "",
        };
        match closing {
            Closing::Tab(title) => self.pick(
                format!("{running} Close the tab “{title}”?"),
                format!("{running}タブ「{title}」を閉じますか?"),
            ),
            Closing::Pane(title) => self.pick(
                format!("{running} Close the pane “{title}”?"),
                format!("{running}ペイン「{title}」を閉じますか?"),
            ),
            Closing::Window => self.pick(
                format!("{running} Close the window?{next_time}"),
                format!("{running}ウィンドウを閉じますか?{next_time}"),
            ),
            Closing::Restart => self.pick(
                format!("{running} Restart yagura?{next_time}"),
                format!("{running}yaguraを再起動しますか?{next_time}"),
            ),
        }
    }

    pub fn restart_button(self) -> (&'static str, &'static str) {
        ("Enter", self.pick("Restart", "再起動"))
    }

    /// About updates, in the line at the bottom: in a few words, and in as few as
    /// possible. `others`: more than this yagura is open.
    pub fn update_words(self, news: News, others: bool) -> [String; 2] {
        let [long, short] = match news {
            News::Question => {
                self.pick(["Use automatic updates?", "Updates?"], ["自動更新を使いますか?", "自動更新?"])
            }
            News::Ready(_) if others => {
                self.pick(["Quit to update", "Update"], ["終了で更新", "更新"])
            }
            News::Ready(_) => self.pick(["Restart to update", "Update"], ["再起動で更新", "更新"]),
            News::New(version, _) => {
                let new = self.pick(format!("New version {version}"), format!("新しい版 {version}"));
                return [new, version.to_string()];
            }
            News::NotInstalled(_) => {
                self.pick(["Update failed", "Update"], ["更新できませんでした", "更新"])
            }
            News::Refused(_) => {
                self.pick(["Update stopped", "Update"], ["更新を中止しました", "更新"])
            }
            News::Silence => {
                self.pick(["Cannot look for updates", "Updates"], ["更新を確かめられません", "更新"])
            }
        };
        [long.into(), short.into()]
    }

    /// What the frame above them says: a title, and the rest. `prefix` is the key before
    /// `u`, if there is one. `comes_back`: what is open will be there again after a restart.
    pub fn about_update(
        self,
        topic: Topic,
        prefix: Option<&str>,
        comes_back: bool,
    ) -> (String, String) {
        let here = env!("CARGO_PKG_VERSION");
        let what = self.pick(
            "yagura asks GitHub for a new version when it starts and once a day. It checks the \
             signature, and only replaces itself when you restart or quit it.",
            "起動したときと1日1回、GitHubに新しい版があるかを見ます。新しい版は署名を確かめてから用意し、\
             入れ替えるのは、あなたが再起動か終了をしたときだけです。",
        );
        let if_used = self.pick(format!("If you use them, {what}"), format!("使うと、{what}"));
        let nothing_changed = self.pick(
            "Nothing was replaced, and this version works as before.",
            "何も入れ替えていません。いまの版はそのまま使えます。",
        );
        match topic {
            Topic::News(News::Question) => {
                let later = match prefix {
                    Some(prefix) => self.pick(
                        format!("You can change it later in the settings or with {prefix} u."),
                        format!("あとで設定か{prefix} uで変えられます。"),
                    ),
                    None => self.pick(
                        "You can change it later in the settings.".into(),
                        "あとで設定から変えられます。".into(),
                    ),
                };
                (
                    self.pick("Use automatic updates?", "自動更新を使いますか?").into(),
                    self.pick(
                        format!("{if_used} Nothing is sent before you answer. {later}"),
                        format!("{if_used}答えるまで通信しません。{later}"),
                    ),
                )
            }
            Topic::Choice { setting: Setting::Unreadable, .. } => (
                self.pick("No updates for now", "いまは更新を確かめません").into(),
                self.pick(
                    "yagura cannot read its settings file, and it may say that you want none.",
                    "設定ファイルを読めません。更新を使わないと書いてあるかもしれないため、通信しません。",
                )
                .into(),
            ),
            Topic::Choice { mode, setting } => {
                let title = match mode {
                    Mode::Auto => self.pick("Automatic updates are on", "自動更新を使っています"),
                    Mode::Notify => {
                        self.pick("yagura tells you about updates", "新しい版があれば知らせます")
                    }
                    Mode::Off => self.pick("Automatic updates are off", "自動更新は使っていません"),
                };
                let this = self.pick(
                    format!("This is version {here}. "),
                    format!("いまの版は{here}です。"),
                );
                let rest = match setting {
                    Setting::Open if mode == Mode::Off => &if_used,
                    Setting::Open => what,
                    _ => self.pick(
                        "The settings file says so: [updates] mode in yagura.toml.",
                        "設定ファイル(yagura.tomlの[updates]のmode)でそう決めています。",
                    ),
                };
                (title.into(), this + rest)
            }
            Topic::News(News::Ready(version)) => {
                let restart = match comes_back {
                    true => self.pick(
                        "A restart ends the programs in your tabs. The tabs and folders come back.",
                        "再起動すると、実行中のプログラムは終了します。タブとフォルダは戻ります。",
                    ),
                    false => self.pick(
                        "A restart closes your tabs and ends the programs in them.",
                        "再起動すると、開いているタブは閉じ、実行中のプログラムは終了します。",
                    ),
                };
                (
                    self.pick(format!("{version} is ready"), format!("{version}の用意ができました")),
                    self.pick(
                        format!(
                            "This is version {here}. {restart} Without one, {version} is installed \
                             the next time you quit yagura."
                        ),
                        format!(
                            "いまの版は{here}です。{restart}再起動しなくても、次に終了したときに\
                             入れ替わります。"
                        ),
                    ),
                )
            }
            Topic::Others(version) => (
                self.pick("Other yaguras are open", "ほかのyaguraが開いています").into(),
                self.pick(
                    format!("{version} is ready. It is installed when you have quit all of them."),
                    format!("{version}の用意はできています。すべてのyaguraを終了すると入れ替わります。"),
                ),
            ),
            Topic::News(News::New(version, by_hand)) => {
                let why = match by_hand {
                    ByHand::Wanted => String::new(),
                    ByHand::Place => self.pick(
                        "yagura cannot replace itself where it is installed. ".into(),
                        "いまの置き場所では、yagura自身が入れ替えることはできません。".into(),
                    ),
                    ByHand::Failing => self.pick(
                        "It could not be installed twice, so yagura does not try it again. ".into(),
                        "入れ替えに2回失敗したので、もう自動では入れません。".into(),
                    ),
                };
                let get = self.pick(
                    format!("This is version {here}. You can download the new one and install it."),
                    format!("いまの版は{here}です。新しい版はページからダウンロードできます。"),
                );
                (
                    self.pick(
                        format!("There is a new version, {version}"),
                        format!("新しい版{version}があります"),
                    ),
                    why + &get,
                )
            }
            Topic::News(News::NotInstalled(version)) => (
                self.pick(
                    format!("{version} was not installed"),
                    format!("{version}に更新できませんでした"),
                ),
                self.pick(
                    format!("It could not take the place of this version, which works as before."),
                    format!("入れ替えの途中で失敗しました。いまの版はそのまま使えます。"),
                ),
            ),
            Topic::News(News::Refused(failure)) => {
                let why = match failure {
                    Failure::App => self.pick(
                        "The app in the download is not signed as yagura is.",
                        "ダウンロードしたアプリの署名が、yaguraのものと合いません。",
                    ),
                    Failure::Refused(_) => self.pick(
                        "The signature of the new version is not right.",
                        "新しい版の署名が合いません。",
                    ),
                    _ => self.pick(
                        "What was downloaded is not the file of the new version.",
                        "ダウンロードした物が、新しい版のファイルと違います。",
                    ),
                };
                (
                    self.pick("Update stopped", "更新を中止しました").into(),
                    self.pick(format!("{why} {nothing_changed}"), format!("{why}{nothing_changed}")),
                )
            }
            Topic::News(News::Silence) => (
                self.pick("Cannot look for updates", "更新を確かめられません").into(),
                self.pick(
                    "For 14 days, yagura could not find out whether there is a new version. Please \
                     look at the page yourself.",
                    "14日以上、新しい版があるかを確かめられていません。ページを見て確かめてください。",
                )
                .into(),
            ),
        }
    }

    /// On the buttons in it.
    pub fn update_deed(self, deed: Deed) -> &'static str {
        match deed {
            Deed::Use => self.pick("Use", "使う"),
            Deed::DoNotUse => self.pick("Don't use", "使わない"),
            Deed::Restart => self.pick("Restart and update", "再起動して更新"),
            Deed::ShowChanges(_) => self.pick("What's new", "変更点を見る"),
            Deed::Get(_) | Deed::GetLatest => self.pick("Open the page", "ページを開く"),
            Deed::Hide(_) => self.pick("Skip this version", "この版は知らせない"),
            Deed::TryAgain => self.pick("Try again", "もう一度試す"),
            Deed::Choose => self.pick("Automatic updates", "自動更新の設定"),
            Deed::Close => self.pick("Close", "閉じる"),
        }
    }

    /// Between the keys that open the frame and those that answer.
    pub fn then_key(self) -> &'static str {
        self.pick("then", "のあとに")
    }

    /// In front of the new name of a tab while it is typed.
    pub fn tab_name(self) -> &'static str {
        self.pick("Name of the tab:", "タブの名前:")
    }

    /// The same for what to search for in copy mode.
    pub fn search_toward(self, down: bool) -> &'static str {
        match down {
            true => self.pick("Search down:", "下へ検索:"),
            false => self.pick("Search up:", "上へ検索:"),
        }
    }

    /// The two answers to that question, with their keys.
    pub fn cancel_button(self) -> (&'static str, &'static str) {
        ("Esc", self.pick("Cancel", "キャンセル"))
    }

    pub fn close_button(self) -> (&'static str, &'static str) {
        ("Enter", self.pick("Close", "閉じる"))
    }

    /// Notification: the agent in the tab or pane `title` waits for the user.
    pub fn waiting(self, title: &str) -> String {
        self.pick(format!("{title}: waiting for input"), format!("{title}: 入力待ち"))
    }

    /// Notification: that agent has finished what it was asked for, or has ended.
    pub fn done(self, title: &str) -> String {
        self.pick(format!("{title}: done"), format!("{title}: 完了"))
    }

    /// Notification: that agent has failed at what it was asked for.
    pub fn failed(self, title: &str) -> String {
        self.pick(format!("{title}: failed"), format!("{title}: 失敗"))
    }

    /// On the card of a program that says it waits, but not in its own words for what.
    pub fn blocked(self, kind: Kind) -> &'static str {
        match kind {
            Kind::Permission => self.pick("Asks for permission", "許可を求めています"),
            Kind::Question => self.pick("Asks a question", "質問しています"),
            Kind::Auth => self.pick("Asks you to log in", "ログインを求めています"),
        }
    }

    /// How long an agent has waited, on the card at the top of the sidebar.
    pub fn waiting_since(self, time: Duration) -> String {
        let minutes = time.as_secs() / 60;
        match minutes {
            0 => self.pick("waiting", "入力待ち").into(),
            1..=59 => self.pick(format!("waiting {minutes} min"), format!("入力待ち {minutes}分")),
            _ => {
                let hours = minutes / 60;
                self.pick(format!("waiting {hours} h"), format!("入力待ち {hours}時間"))
            }
        }
    }

    /// The same in as few characters as possible. Seconds count only for what
    /// is going on right now.
    pub fn short_time(self, time: Duration, with_seconds: bool) -> String {
        let seconds = time.as_secs();
        match seconds {
            0..=59 if !with_seconds => String::new(),
            0..=59 => self.pick(format!("{seconds}s"), format!("{seconds}秒")),
            60..=3599 => {
                let minutes = seconds / 60;
                self.pick(format!("{minutes}m"), format!("{minutes}分"))
            }
            _ => {
                let hours = seconds / 3600;
                self.pick(format!("{hours}h"), format!("{hours}時間"))
            }
        }
    }

    /// Below the agents that wait: there are others.
    pub fn more_waiting(self, count: usize) -> String {
        self.pick(format!("{count} more waiting"), format!("ほか{count}件が入力待ち"))
    }

    /// What finds the tabs with agents that wait.
    pub fn waiting_query(self) -> &'static str {
        self.pick("waiting", "入力待ち")
    }

    /// The agents that wait, in the line at the bottom: from long to short.
    pub fn waiting_notes(self, name: &str, time: Duration, count: usize) -> Vec<String> {
        let time = self.short_time(time, false);
        let more = count - 1;
        let mut long = [name, &time].join(" ").trim_end().to_string();
        if more > 0 {
            long += &self.pick(format!(" +{more}"), format!(" ほか{more}件"));
        }
        let all = self.pick(format!("{count} waiting"), format!("入力待ち{count}"));
        vec![long, all, count.to_string()]
    }

    /// How many agents work, have failed and are done, in the same line.
    pub fn agents(self, working: usize, failed: usize, done: usize) -> String {
        let count = |n: usize, en: &str, ja: &str| {
            (n > 0).then(|| self.pick(format!("{n} {en}"), format!("{ja} {n}")))
        };
        let counts = [
            count(working, "working", "作業中"),
            count(failed, "failed", "失敗"),
            count(done, "done", "完了"),
        ];
        let counts: Vec<String> = counts.into_iter().flatten().collect();
        counts.join(self.pick(", ", "、"))
    }

    /// On the frame of a pane that has the tab to itself for now.
    pub fn zoomed(self, panes: usize) -> String {
        self.pick(format!("zoomed (1 of {panes})"), format!("最大化中 (全{panes}枚)"))
    }

    /// On the frame of a pane in copy mode: how far it is scrolled up, and how
    /// far it can be.
    pub fn copy_position(self, (at, all): (usize, usize)) -> String {
        self.pick(format!("copy mode {at}/{all}"), format!("コピーモード {at}/{all}"))
    }

    /// On the frame of a pane: what to click on to go on with the conversation that an
    /// agent had there.
    pub fn resume(self, agent: &str) -> String {
        self.pick(format!("Continue {agent}"), format!("続きあり: {agent}"))
    }

    /// The keys after the prefix that are needed most, for as long as yagura waits
    /// for one of them. The last one leads to all others. `split`: the tab has
    /// several panes.
    pub fn guide(self, split: bool) -> Hints {
        let keys = [
            (true, "c", self.pick("new tab", "新規タブ")),
            (true, ",", self.pick("rename tab", "タブの名前を変更")),
            (true, "&", self.pick("close tab", "タブを閉じる")),
            (true, "w", self.pick("all tabs", "タブの一覧")),
            (true, "%", self.pick("split right", "右に分割")),
            (true, "\"", self.pick("split down", "下に分割")),
            (split, "o", self.pick("next pane", "次のペイン")),
            (true, "[", self.pick("copy mode", "コピーモード")),
            (split, "z", self.pick("zoom pane", "ペインを最大化")),
            (split, "!", self.pick("pane to tab", "ペインを別のタブに")),
            (split, "x", self.pick("close pane", "ペインを閉じる")),
            (split, "{", self.pick("swap panes", "ペインを入れ替え")),
            (true, "n", self.pick("next tab", "次のタブ")),
            (true, "p", self.pick("previous tab", "前のタブ")),
            (true, "l", self.pick("last tab", "直前のタブ")),
            (true, "?", self.pick("all keys", "全部のキー")),
        ];
        let keys = keys.into_iter().filter(|(shown, ..)| *shown);
        keys.map(|(_, key, does)| (key, does)).collect()
    }

    /// What can be done while yagura waits for the key after the prefix, for the
    /// line at the bottom, as the others here. If there is no room for all of
    /// them, the last one stays the longest: it is the way out.
    pub fn prefix_hints(self) -> Hints {
        vec![("Esc", self.pick("cancel", "やめる"))]
    }

    /// While the panes show their numbers.
    pub fn number_hints(self) -> Hints {
        vec![("1-9", self.pick("go to pane", "そのペインへ")), ("Esc", self.pick("close", "閉じる"))]
    }

    /// What letting go of a dragged tab over a pane does.
    pub fn split_to(self, side: Toward) -> &'static str {
        match side {
            Toward::Left => self.pick("split left", "左に分割"),
            Toward::Right => self.pick("split right", "右に分割"),
            Toward::Up => self.pick("split up", "上に分割"),
            Toward::Down => self.pick("split down", "下に分割"),
        }
    }

    /// The same for a pane of the same tab.
    pub fn move_to(self, side: Toward) -> &'static str {
        match side {
            Toward::Left => self.pick("move it to the left", "左へ移動"),
            Toward::Right => self.pick("move it to the right", "右へ移動"),
            Toward::Up => self.pick("move it above", "上へ移動"),
            Toward::Down => self.pick("move it below", "下へ移動"),
        }
    }

    /// The same if that is where the pane is already.
    pub fn stay(self) -> &'static str {
        self.pick("leave it there", "いまのまま")
    }

    /// The same for a pane over the list of tabs.
    pub fn make_tab(self) -> &'static str {
        self.pick("make it a tab", "独立したタブに")
    }

    /// The same for a tab that is still in the list, or a project.
    pub fn put_here(self) -> &'static str {
        self.pick("put it here", "ここに移動")
    }

    /// Why nothing can be dropped here.
    pub fn refusal(self, refusal: Refusal) -> &'static str {
        match refusal {
            Refusal::Itself => self.pick(
                "A tab cannot go into itself",
                "タブを自分自身の中には入れられません",
            ),
            Refusal::NoRoom => self.pick("Too little room here", "狭すぎて入りません"),
            Refusal::Project => self.pick(
                "A project only moves within the list",
                "プロジェクトは一覧の中だけで動かせます",
            ),
        }
    }

    /// What letting go of so many files over a pane does.
    pub fn insert_paths(self, count: usize) -> &'static str {
        match count {
            1 => self.pick("insert the path", "パスを入れる"),
            _ => self.pick("insert the paths", "パスを入れる"),
        }
    }

    /// Why files cannot be dropped there.
    pub fn unfit(self, unfit: Unfit) -> &'static str {
        match unfit {
            Unfit::Name => {
                self.pick("This name is not safe in a terminal", "端末に入れると危ない名前です")
            }
            Unfit::Elsewhere => {
                self.pick("This shell cannot get to the file", "このシェルからは開けない場所です")
            }
            Unfit::TooLarge => {
                self.pick("Too large to make a copy of", "大きすぎて写しを取れません")
            }
            Unfit::Gone => {
                self.pick("No copy could be made of it", "写しを取れませんでした")
            }
        }
    }

    /// While something is dragged: what letting go does, or why it does nothing.
    pub fn drag_hints(self, drop: Result<&'static str, Option<Refusal>>) -> Hints {
        let drop = match drop {
            Ok(does) => Some((self.pick("Drop to", "放すと"), does)),
            Err(refusal) => refusal.map(|refusal| ("", self.refusal(refusal))),
        };
        drop.into_iter().chain([("Esc", self.pick("cancel", "やめる"))]).collect()
    }

    /// While the renaming of a tab is under way.
    pub fn rename_hints(self) -> Hints {
        vec![
            ("Enter", self.pick("rename", "決定")),
            ("Ctrl+U", self.pick("clear", "消す")),
            ("Esc", self.pick("cancel", "やめる")),
        ]
    }

    /// In place of an empty name.
    pub fn automatic_name(self) -> &'static str {
        self.pick("automatic name", "自動の名前")
    }

    /// While the list of `all_keys` is open.
    pub fn list_hints(self, scrolls: bool) -> Hints {
        let scroll = scrolls.then_some(("↑ ↓", self.pick("scroll", "スクロール")));
        scroll.into_iter().chain([("Esc", self.pick("close", "閉じる"))]).collect()
    }

    /// The title of that list.
    pub fn keys(self) -> &'static str {
        self.pick("Keys", "キーの一覧")
    }

    /// The keys that work without the prefix, in the order of the README. Two keys
    /// have a space between them, as in all of the list.
    fn shortcuts(self, os: Os) -> Vec<(String, &'static str)> {
        let mac = os == Os::Mac;
        // With one more key held than the others.
        let more = |key: &str| if mac { format!("⌘⇧{key}") } else { format!("Ctrl+Shift+Alt+{key}") };
        let both = |one: &str, other: &str| format!("{} {}", os.chord(one), os.chord(other));
        let arrow = self.pick("Arrow", "矢印");
        let (tabs, arrow) = match mac {
            true => (both("}", "{"), format!("⌘⌥{arrow}")),
            false => ("Ctrl+Tab Ctrl+Shift+Tab".into(), os.chord(arrow)),
        };
        // The other systems have only one shell to offer.
        let pick = (os == Os::Windows)
            .then(|| (more("T"), self.pick("New tab, pick a shell", "シェルを選んで新しいタブ")));
        let mut keys = vec![(os.chord("T"), self.pick("New tab", "新しいタブ"))];
        keys.extend(pick);
        keys.extend([
            (os.chord("W"), self.pick("Close the pane", "ペインを閉じる")),
            (tabs, self.pick("Next, previous tab", "次のタブ、前のタブ")),
            (os.chord("1-9"), self.pick("Go to tab 1 to 9", "1〜9番目のタブ")),
            (os.chord("J"), self.pick("Next tab to look at", "入力待ちか完了のタブ")),
            (os.chord("P"), self.pick("Find a tab", "タブを探す")),
            (os.chord("B"), self.pick("Tabs on top, and back", "タブを上に、左に")),
            (os.chord("D"), self.pick("Split right", "右に分割")),
            (more("D"), self.pick("Split down", "下に分割")),
            (both("]", "["), self.pick("Next, previous pane", "次のペイン、前のペイン")),
            (arrow, self.pick("Go to the pane there", "その方向のペインへ")),
            (os.chord("F"), self.pick("Search", "検索")),
            (both("C", "V"), self.pick("Copy, paste", "コピー、貼り付け")),
        ]);
        keys
    }

    /// All keys after the prefix and what they do, in groups. Two keys have a
    /// space between them. `updates`: this yagura can update itself.
    fn prefix_keys(self, updates: bool) -> Vec<(&'static str, Hints)> {
        let arrow = self.pick("Arrow", "矢印");
        let mut general = vec![
            ("?", self.pick("This list", "この一覧")),
            ("[", self.pick("Copy mode", "コピーモード")),
            ("]", self.pick("Paste", "貼り付け")),
            ("r", self.pick("Continue a conversation", "会話の続き")),
        ];
        if updates {
            general.push(("u", self.pick("Updates", "自動更新")));
        }
        vec![
            (self.pick("general", "全般"), general),
            (self.pick("tabs", "タブ"), vec![
                ("c", self.pick("New tab", "新しいタブ")),
                ("n p", self.pick("Next, previous tab", "次のタブ、前のタブ")),
                ("l", self.pick("The tab you came from", "直前のタブ")),
                ("1-9 0", self.pick("Go to tab 1 to 9, 10", "1〜9番目、10番目のタブ")),
                ("w f", self.pick("Find a tab", "タブを探す")),
                (",", self.pick("Rename the tab", "タブの名前を変える")),
                ("&", self.pick("Close the tab", "タブを閉じる")),
            ]),
            (self.pick("panes", "ペイン"), vec![
                ("% \"", self.pick("Split right, down", "右に分割、下に分割")),
                (arrow, self.pick("Go to the pane there", "その方向のペインへ")),
                ("o ;", self.pick("Next, last used pane", "次のペイン、直前のペイン")),
                ("q", self.pick("Pick one by its number", "番号を出して選ぶ")),
                ("z", self.pick("Zoom, and back", "最大化と、その取り消し")),
                ("{ }", self.pick("Swap: previous, next", "前、次のペインと入れ替え")),
                ("!", self.pick("Make it a tab", "独立したタブに")),
                ("x", self.pick("Close the pane", "ペインを閉じる")),
                (self.pick("Ctrl+Arrow", "Ctrl+矢印"), self.pick("Move an edge", "境界を動かす")),
                (self.pick("Alt+Arrow", "Alt+矢印"), self.pick("The same, by 5", "境界を5ずつ動かす")),
            ]),
            (self.pick("layout", "並べ方"), vec![
                ("E", self.pick("Make all the same size", "大きさをそろえる")),
                ("Ctrl+o", self.pick("Rotate the panes", "位置を順に送る")),
                ("Space", self.pick("Next of these five:", "次の並べ方(下の5つ)")),
                ("Alt+1", self.pick("Side by side", "左右に並べる")),
                ("Alt+2", self.pick("Stacked", "上下に並べる")),
                ("Alt+3", self.pick("Large one at the top", "大きいペインを上に")),
                ("Alt+4", self.pick("Large one on the left", "大きいペインを左に")),
                ("Alt+5", self.pick("Tiled", "タイル状")),
            ]),
        ]
    }

    /// The keys in copy mode, which come without the prefix.
    fn copy_keys(self) -> Hints {
        vec![
            ("h j k l", self.pick("Move", "移動")),
            ("w b", self.pick("Next, previous word", "次の単語、前の単語")),
            ("0 $", self.pick("Start, end of the line", "行頭、行末")),
            ("Ctrl+U Ctrl+D", self.pick("Half a page", "半ページ")),
            ("g G", self.pick("Top, bottom", "先頭、末尾")),
            ("Space v", self.pick("Start selecting", "選択を始める")),
            ("Enter y", self.pick("Copy, and leave", "コピーして終わる")),
            ("/ ?", self.pick("Search down, up", "下へ、上へ検索")),
            ("n N", self.pick("Next, previous match", "次の一致、前の一致")),
            ("Esc q", self.pick("Leave", "終わる")),
        ]
    }

    /// The list of all these keys: first those that need no prefix. `prefix` twice
    /// sends it to the program.
    pub fn all_keys(self, prefix: &str, os: Os, updates: bool) -> Vec<(String, Vec<Key>)> {
        let any_time = self.shortcuts(os).into_iter();
        let any_time = any_time.map(|(keys, does)| Key { keys, does: does.into() }).collect();
        let mut groups = vec![(self.pick("At any time", "いつでも").to_string(), any_time)];
        groups.extend(self.prefix_keys(updates).into_iter().map(|(name, keys)| {
            let after = self.pick(format!("After {prefix}: "), format!("{prefix} のあと: "));
            (after + name, Key::all(keys))
        }));
        groups[1].1.push(Key { keys: prefix.into(), does: self.send_prefix(prefix) });
        groups.push((self.pick("In copy mode", "コピーモードの中").into(), Key::all(self.copy_keys())));
        groups
    }

    fn send_prefix(self, prefix: &str) -> String {
        self.pick(format!("Send {prefix} itself"), format!("{prefix}そのものを送る"))
    }

    /// The same while the list of tabs or shells is open.
    pub fn switcher_hints(self) -> Hints {
        vec![
            ("↑ ↓", self.pick("move", "選択")),
            ("Enter", self.pick("open", "決定")),
            ("Esc", self.pick("close", "閉じる")),
        ]
    }

    /// In that list if there is nothing to choose from.
    pub fn nothing_found(self) -> &'static str {
        self.pick("Nothing found", "見つかりません")
    }

    /// The same while searching the scrollback.
    pub fn search_hints(self) -> Hints {
        vec![
            ("Enter", self.pick("previous", "上へ")),
            ("Shift+Enter", self.pick("next", "下へ")),
            ("Esc", self.pick("close", "閉じる")),
        ]
    }

    /// Next to what was searched for.
    pub fn no_match(self) -> &'static str {
        self.pick("no match", "一致なし")
    }

    /// The same in copy mode.
    pub fn copy_hints(self) -> Hints {
        vec![
            ("Space", self.pick("select", "選択")),
            ("Enter", self.pick("copy", "コピー")),
            ("/", self.pick("search", "検索")),
            ("n", self.pick("next match", "次の一致")),
            ("Esc", self.pick("leave", "終わる")),
        ]
    }

    /// The same while typing what to search for in copy mode.
    pub fn copy_search_hints(self) -> Hints {
        vec![("Enter", self.pick("search", "検索")), ("Esc", self.pick("cancel", "やめる"))]
    }

    /// One line about the settings file. In a narrow window its end is cut off,
    /// so what helps most comes first.
    pub fn message(self, message: &Message) -> String {
        match message {
            Message::Mistake { line, problem } => {
                let what = self.problem(problem);
                let so = self.pick(" (settings not applied)", "(設定は反映していません)");
                format!("yagura.toml:{line}: {what}{so}")
            }
            Message::CannotRead(err) => title::sanitize(&self.pick(
                format!("Cannot read yagura.toml, settings not applied: {err}"),
                format!("yagura.tomlを読めないため、設定を反映していません: {err}"),
            )),
            Message::Unknown { line, what } => {
                format!("yagura.toml:{line}: {}", self.unknown(what))
            }
            Message::More(count) => {
                self.pick(format!("… and {count} more"), format!("… ほか{count}件"))
            }
            Message::FoldersGone(count) => self.pick(
                match count {
                    1 => "1 folder is not there any more. Its pane starts in your home folder".into(),
                    _ => format!(
                        "{count} folders are not there any more. Their panes start in your home folder"
                    ),
                },
                format!(
                    "見つからないフォルダが{count}{}あります。そのペインはホームで開きました",
                    if count < &10 { "つ" } else { "個" }
                ),
            ),
        }
    }

    /// What has no meaning in the settings file.
    fn unknown(self, what: &What) -> String {
        match what {
            What::Setting(name) => {
                let name = self.quoted(name);
                self.pick(format!("unknown setting {name}"), format!("{name}という設定はありません"))
            }
            What::Color(text) => {
                let (text, example) = (self.quoted(text), self.quoted("#1e2127"));
                self.pick(
                    format!("cannot read color {text}; write it like {example}"),
                    format!("{text}は色として読めません(例: {example})"),
                )
            }
            What::Key(text) => {
                let [text, example, none] = [text, "C-b", "none"].map(|text| self.quoted(text));
                self.pick(
                    format!("{text} is not a key; write it like {example}, or {none}"),
                    format!("{text}というキーはありません(例: {example}、使わないなら{none})"),
                )
            }
            What::Value { value, known } => {
                let value = self.quoted(value);
                let known = known.iter().map(|value| self.quoted(value)).collect::<Vec<_>>();
                self.pick(
                    format!("unknown value {value} (known: {})", known.join(", ")),
                    format!("{value}という値はありません(使えるのは{})", known.concat()),
                )
            }
        }
    }

    /// What keeps the settings file from being used.
    pub fn problem(self, problem: &Problem) -> String {
        match problem {
            Problem::NotUtf8 => {
                self.pick("this is not UTF-8 text", "UTF-8のテキストではありません").into()
            }
            Problem::Missing(key) => {
                self.pick(format!("`{key}` is missing"), format!("「{key}」がありません"))
            }
            Problem::WrongType { wanted: Type::Bool, found } => {
                self.expected(self.pick("true or false", "trueかfalse"), self.type_name(*found))
            }
            Problem::WrongType { wanted, found } => {
                self.expected(self.type_name(*wanted), self.type_name(*found))
            }
            Problem::OutOfRange(value) => {
                self.pick(format!("{value} is out of range"), format!("{value}は範囲外です"))
            }
            Problem::Unexpected { wanted, found } => {
                let line_end = self.pick("the end of the line", "行の終わり");
                let wanted = match wanted {
                    Wanted::Token(token) => self.quoted(token),
                    Wanted::Key => self.pick("a key", "キー").into(),
                    Wanted::Value => self.pick("a value", "値").into(),
                    Wanted::LineEnd => line_end.into(),
                };
                let found = match found {
                    None => self.pick("the end of the file", "ファイルの終わり").into(),
                    Some('\r' | '\n') => line_end.into(),
                    Some(c) => self.quoted(&c.escape_debug().to_string()),
                };
                self.expected(&wanted, &found)
            }
            Problem::ControlCharacter => {
                self.pick("there is a control character here", "ここに制御文字があります").into()
            }
            Problem::DefinedTwice => self.pick("defined twice", "2回定義されています").into(),
            Problem::CannotAdd => self
                .pick(
                    "this already has a value that nothing can be added to",
                    "すでに値があり、何も足せません",
                )
                .into(),
            Problem::TooDeep => self.pick("nested too deep", "入れ子が深すぎます").into(),
            Problem::OpenString => {
                self.pick("this string does not end", "文字列が閉じていません").into()
            }
            Problem::NoSuchEscape => self
                .pick(
                    r"no such escape; write \\ for a backslash, or use '...'",
                    r"このエスケープはありません。\は\\と書くか、'...'を使ってください",
                )
                .into(),
            Problem::BadHexEscape { digits } => self.pick(
                format!("expected the {digits} hex digits of a character"),
                format!("ここには文字を表す{digits}桁の16進数が必要です"),
            ),
            Problem::DateOrTime => {
                self.pick("dates and times are not supported", "日付と時刻は使えません").into()
            }
            Problem::NotAValue(token) => {
                let token = self.quoted(token);
                self.pick(
                    format!("cannot read {token}; text goes in quotes"),
                    format!("{token}を読み取れません。文字列は引用符で囲んでください"),
                )
            }
        }
    }

    fn expected(self, wanted: &str, found: &str) -> String {
        self.pick(
            format!("expected {wanted}, found {found}"),
            format!("ここは{wanted}のはずですが、{found}です"),
        )
    }

    fn type_name(self, value: Type) -> &'static str {
        match value {
            Type::String => self.pick("a string", "文字列"),
            Type::Integer => self.pick("an integer", "整数"),
            Type::Float => self.pick("a float", "小数"),
            Type::Number => self.pick("a number", "数値"),
            Type::Bool => self.pick("a boolean", "真偽値"),
            Type::Array => self.pick("an array", "配列"),
            Type::Table => self.pick("a table", "テーブル"),
        }
    }

    /// Text from the settings file, without what could garble the line and not
    /// too long.
    fn quoted(self, text: &str) -> String {
        let text = title::fit(text, MAX_QUOTED);
        self.pick(format!("`{text}`"), format!("「{text}」"))
    }

    /// An item of the macOS application menu, by the action it sends. None for
    /// what is not a text of ours.
    #[cfg(any(target_os = "macos", test))]
    pub fn menu_item(self, action: &str) -> Option<&'static str> {
        Some(match action {
            "orderFrontStandardAboutPanel:" => self.pick("About yagura", "yaguraについて"),
            "hide:" => self.pick("Hide yagura", "yaguraを隠す"),
            "hideOtherApplications:" => self.pick("Hide Others", "ほかを隠す"),
            "unhideAllApplications:" => self.pick("Show All", "すべてを表示"),
            "terminate:" => self.pick("Quit yagura", "yaguraを終了"),
            _ => return None,
        })
    }

    /// The one item in that menu that opens another menu.
    #[cfg(target_os = "macos")]
    pub fn services_menu(self) -> &'static str {
        self.pick("Services", "サービス")
    }
}

/// What finds a tab in this state when searching the tabs: the words of every
/// language, whichever one the window is in.
pub fn state_words(state: State) -> &'static str {
    match state {
        State::NeedsInput => "needs waiting 入力待ち",
        State::Working => "working 作業中",
        State::Done => "done 完了",
        State::Failed => "failed error 失敗",
        State::Idle | State::Resting => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_system_unless_told_otherwise() {
        for os in ["ja", "ja-JP", "ja_JP.UTF-8", "JA"] {
            assert_eq!(Lang::new("auto", os), Lang::Ja, "{os}");
            assert_eq!(Lang::new("en", os), Lang::En, "{os}");
        }
        // jam is a language too (Jamaican Creole).
        for os in ["en-US", "fr", "zh-TW", "jam", "C", ""] {
            assert_eq!(Lang::new("auto", os), Lang::En, "{os}");
            assert_eq!(Lang::new("ja", os), Lang::Ja, "{os}");
        }
        assert_eq!(Lang::new("Klingon", "ja"), Lang::Ja, "an unknown one is \"auto\"");
    }

    #[test]
    fn counts_processes_in_both_languages() {
        let names = ["claude", "vim", "top"].map(String::from);
        for (n, en, ja) in [
            (1, "“claude” is running.", "「claude」が実行中です。"),
            (2, "“claude” and 1 other process are running.", "「claude」など2件のプロセスが実行中です。"),
            (3, "“claude” and 2 other processes are running.", "「claude」など3件のプロセスが実行中です。"),
        ] {
            assert_eq!(
                Lang::En.confirm_close(&names[..n], Closing::Window, false),
                format!("{en} Close the window?")
            );
            assert_eq!(
                Lang::Ja.confirm_close(&names[..n], Closing::Window, false),
                format!("{ja}ウィンドウを閉じますか?")
            );
        }
        assert_eq!(
            Lang::En.confirm_close(&names[..1], Closing::Tab("Fix it"), true),
            "“claude” is running. Close the tab “Fix it”?"
        );
        assert_eq!(
            Lang::Ja.confirm_close(&names[..1], Closing::Pane("Fix it"), true),
            "「claude」が実行中です。ペイン「Fix it」を閉じますか?"
        );
        assert_eq!(
            Lang::En.confirm_close(&names[..1], Closing::Restart, true),
            "“claude” is running. Restart yagura? \
             Your tabs and folders will be there again the next time."
        );
        assert_eq!(
            Lang::Ja.confirm_close(&names[..1], Closing::Window, true),
            "「claude」が実行中です。ウィンドウを閉じますか?次に開くと、タブとフォルダは戻ります。"
        );
    }

    #[test]
    fn times_are_short() {
        let after = Duration::from_secs;
        for (seconds, en, ja) in [
            (0, ("0s", "", "waiting"), ("0秒", "", "入力待ち")),
            (59, ("59s", "", "waiting"), ("59秒", "", "入力待ち")),
            (60, ("1m", "1m", "waiting 1 min"), ("1分", "1分", "入力待ち 1分")),
            (3599, ("59m", "59m", "waiting 59 min"), ("59分", "59分", "入力待ち 59分")),
            (90_000, ("25h", "25h", "waiting 25 h"), ("25時間", "25時間", "入力待ち 25時間")),
        ] {
            for (lang, wanted) in [(Lang::En, en), (Lang::Ja, ja)] {
                let time = after(seconds);
                let (with, without) = (lang.short_time(time, true), lang.short_time(time, false));
                assert_eq!((&*with, &*without, &*lang.waiting_since(time)), wanted);
            }
        }
    }

    #[test]
    fn the_status_line_counts_agents() {
        assert_eq!(Lang::En.agents(2, 0, 1), "2 working, 1 done");
        assert_eq!(Lang::Ja.agents(2, 0, 1), "作業中 2、完了 1");
        assert_eq!(Lang::En.agents(2, 1, 1), "2 working, 1 failed, 1 done");
        assert_eq!(Lang::Ja.agents(0, 1, 0), "失敗 1");
        assert_eq!(Lang::En.agents(0, 0, 3), "3 done");
        assert_eq!(Lang::En.agents(0, 0, 0), "");
        let time = Duration::from_secs(130);
        assert_eq!(Lang::En.waiting_notes("Fix it", time, 1), ["Fix it 2m", "1 waiting", "1"]);
        assert_eq!(Lang::En.waiting_notes("Fix it", Duration::ZERO, 3)[0], "Fix it +2");
        assert_eq!(Lang::Ja.waiting_notes("直す", time, 3), ["直す 2分 ほか2件", "入力待ち3", "3"]);
    }

    /// The list of keys names every key there is, and no other.
    #[test]
    fn the_list_of_keys_is_complete() {
        use crate::copy_mode::Command;
        use crate::prefix::Press;
        let all = Lang::En.all_keys("Ctrl+B", Os::HERE, true);
        // The first ones are checked in `shortcuts`.
        let (in_copy_mode, after_prefix) = all[1..].split_last().unwrap();
        let after_prefix = after_prefix.iter().flat_map(|(_, keys)| keys);
        let listed: Vec<&str> = after_prefix.flat_map(|key| key.keys.split(' ')).collect();
        // Of the capital letters, only E.
        assert!(listed.contains(&"E"));
        for c in (' '..='~').filter(|c| !c.is_ascii_uppercase()).map(String::from) {
            let name = match c.as_str() {
                " " => "Space",
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => "1-9",
                c => c,
            };
            assert_eq!(listed.contains(&name), Press::of_text(&c).is_bound(), "{c}");
        }
        for key in in_copy_mode.1.iter().flat_map(|key| key.keys.split(' ')) {
            let known = key.chars().count() > 1 || Command::of(&Press::of_text(key)).is_some();
            assert!(known, "{key}");
        }
        for lang in [Lang::En, Lang::Ja] {
            let keys = |split| lang.guide(split).into_iter().map(|(key, _)| key);
            assert!(keys(true).chain(keys(false)).all(|key| listed.contains(&key)));
            assert_eq!((keys(true).count(), keys(false).count()), (16, 11));
            assert_eq!(keys(false).last(), Some("?"));
        }
    }

    #[test]
    fn knows_the_macos_menu() {
        assert_eq!(Lang::En.menu_item("terminate:"), Some("Quit yagura"));
        assert_eq!(Lang::Ja.menu_item("terminate:"), Some("yaguraを終了"));
        assert_eq!(Lang::Ja.menu_item("paste:"), None);
    }
    #[test]
    fn tells_what_is_wrong_in_both_languages() {
        let mistake = |problem| Message::Mistake { line: 3, problem };
        for (message, en, ja) in [
            (
                mistake(Problem::WrongType { wanted: Type::Number, found: Type::String }),
                "yagura.toml:3: expected a number, found a string (settings not applied)",
                "yagura.toml:3: ここは数値のはずですが、文字列です(設定は反映していません)",
            ),
            (
                mistake(Problem::Unexpected { wanted: Wanted::Token("]"), found: None }),
                "yagura.toml:3: expected `]`, found the end of the file (settings not applied)",
                "yagura.toml:3: ここは「]」のはずですが、ファイルの終わりです(設定は反映していません)",
            ),
            (
                Message::Unknown { line: 3, what: What::Setting("siez".into()) },
                "yagura.toml:3: unknown setting `siez`",
                "yagura.toml:3: 「siez」という設定はありません",
            ),
            (
                Message::Unknown { line: 3, what: What::Color("#123".into()) },
                "yagura.toml:3: cannot read color `#123`; write it like `#1e2127`",
                "yagura.toml:3: 「#123」は色として読めません(例: 「#1e2127」)",
            ),
            (
                Message::Unknown {
                    line: 3,
                    what: What::Value { value: "left".into(), known: &["sidebar", "top"] },
                },
                "yagura.toml:3: unknown value `left` (known: `sidebar`, `top`)",
                "yagura.toml:3: 「left」という値はありません(使えるのは「sidebar」「top」)",
            ),
            (Message::More(12), "… and 12 more", "… ほか12件"),
            (
                Message::FoldersGone(1),
                "1 folder is not there any more. Its pane starts in your home folder",
                "見つからないフォルダが1つあります。そのペインはホームで開きました",
            ),
            (
                Message::FoldersGone(12),
                "12 folders are not there any more. Their panes start in your home folder",
                "見つからないフォルダが12個あります。そのペインはホームで開きました",
            ),
        ] {
            assert_eq!(Lang::En.message(&message), en);
            assert_eq!(Lang::Ja.message(&message), ja);
        }
    }

    #[test]
    fn text_from_the_settings_file_is_fit_to_show() {
        for lang in [Lang::En, Lang::Ja] {
            let mistake = |problem| lang.message(&Message::Mistake { line: 1, problem });
            let text = format!("a\u{1b}[31m\n\u{202e}b{}", "漢".repeat(100_000));
            for what in [
                What::Setting(text.clone()),
                What::Color(text.clone()),
                What::Key(text.clone()),
                What::Value { value: text, known: &["sidebar", "top"] },
            ] {
                let line = lang.message(&Message::Unknown { line: 7, what });
                assert!(line.contains("a[31mb漢") && line.contains("漢…"), "{line}");
                assert!(line.chars().count() < 110, "{line}");
            }

            let token = mistake(Problem::NotAValue("x".repeat(100_000)));
            assert!(token.chars().count() < 120, "{token}");
            let found = Problem::Unexpected { wanted: Wanted::Key, found: Some('\u{202e}') };
            assert!(!mistake(found).contains('\u{202e}'));
        }
    }

    /// Windows ends some of its messages with a line break.
    #[test]
    fn an_error_of_the_system_stays_on_one_line() {
        let message = Message::CannotRead("The file is in use.\r\n".into());
        for lang in [Lang::En, Lang::Ja] {
            assert!(lang.message(&message).ends_with(": The file is in use."));
        }
    }
}
