//! Everything yagura itself says in its window, its notifications and (on
//! macOS) its menu, in each of its languages. A text without one of its
//! translations does not compile: `Lang::pick` takes one for every language.
//!
//! The log and standard error are not here. They are in English only, so that
//! whoever reads a bug report can read them. What is wrong with the settings file
//! goes to the log too, always as `Lang::En`.

use crate::config::Message;
use crate::gfx::BadgeState;
use crate::title;
use crate::toml::{Problem, Type, Wanted, What};

/// The most characters shown of a name or a value from the settings file.
const MAX_QUOTED: usize = 40;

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

    /// In front of what is typed to search the scrollback.
    pub fn search(self) -> &'static str {
        self.pick("Search:", "検索:")
    }

    /// The same for the list of shells.
    pub fn shell(self) -> &'static str {
        self.pick("Shell", "シェル")
    }

    /// The question before something is closed that still runs programs.
    /// `running` has their names, at least one.
    pub fn confirm_close(self, running: &[String], closing: Closing) -> String {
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
                format!("{running} Close the window?"),
                format!("{running}ウィンドウを閉じますか?"),
            ),
        }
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
    pub fn cancel_button(self) -> &'static str {
        self.pick("Esc  Cancel", "Esc  キャンセル")
    }

    pub fn close_button(self) -> &'static str {
        self.pick("Enter  Close", "Enter  閉じる")
    }

    /// Notification: the agent in the tab or pane `title` waits for the user.
    pub fn waiting(self, title: &str) -> String {
        self.pick(format!("{title}: waiting for input"), format!("{title}: 入力待ち"))
    }

    /// Notification: that agent has exited.
    pub fn done(self, title: &str) -> String {
        self.pick(format!("{title}: done"), format!("{title}: 完了"))
    }

    /// The keys shown at the bottom of the sidebar, one string per line. Two
    /// keys on a line have two spaces or more between them, which is where the
    /// line is broken if it is too long (see `Gfx::lay_out_hints`).
    /// `split`: the tab has several panes. `waiting`: a tab waits or is done.
    pub fn key_hints(self, macos: bool, split: bool, waiting: bool) -> Vec<&'static str> {
        // ⌘ on macOS; ^⇧ (Ctrl+Shift) on Windows and Linux.
        let hints = if macos {
            [
                (true, self.pick("⌘T New tab  ⌘W Close", "⌘T 新規タブ  ⌘W 閉じる")),
                (true, self.pick("⌘D Split  ⌘⇧D Split down", "⌘D 分割  ⌘⇧D 上下分割")),
                (true, self.pick("⌘P Find tab  ⌘F Search", "⌘P タブ検索  ⌘F 検索")),
                (split, self.pick("⌘[ ⌘] Switch pane", "⌘[ ⌘] ペイン切替")),
                (split, self.pick("⌘⌥Arrow Go to pane", "⌘⌥矢印 ペイン移動")),
                (waiting, self.pick("⌘J Next waiting tab", "⌘J 入力待ちタブへ")),
                (true, self.pick("⌘{ ⌘} Switch tab  ⌘B Sidebar", "⌘{ ⌘} タブ移動  ⌘B 一覧")),
            ]
        } else {
            [
                (true, self.pick("^⇧T New tab  ^⇧W Close", "^⇧T 新規タブ  ^⇧W 閉じる")),
                (true, self.pick("^⇧D Split (+Alt down)", "^⇧D 分割(+Alt 上下)")),
                (true, self.pick("^⇧P Find tab  ^⇧F Search", "^⇧P タブ検索  ^⇧F 検索")),
                (split, self.pick("^⇧[ ^⇧] Switch pane", "^⇧[ ^⇧] ペイン切替")),
                (split, self.pick("^⇧Arrow Go to pane", "^⇧矢印 ペイン移動")),
                (waiting, self.pick("^⇧J Next waiting tab", "^⇧J 入力待ちタブへ")),
                (true, self.pick("^Tab Next tab  ^⇧B Sidebar", "^Tab タブ移動  ^⇧B 一覧")),
            ]
        };
        hints.into_iter().filter(|(shown, _)| *shown).map(|(_, hint)| hint).collect()
    }

    /// The same after the prefix, for as long as yagura waits for a key: what
    /// it can be. `split` as above.
    pub fn prefix_hints(self, split: bool) -> Vec<&'static str> {
        let hints = [
            (true, self.pick("Now press a key:", "続けて押すキー:")),
            (true, self.pick("? All keys  esc Cancel", "? 全部のキー  esc やめる")),
            (true, self.pick("c New tab  & Close tab", "c 新規タブ  & タブを閉じる")),
            (true, self.pick("n p Next, previous tab", "n p 次、前のタブ")),
            (true, self.pick("1-9 Go to tab  l Last", "1-9 番号のタブ  l 直前")),
            (true, self.pick("w Find tab  , Rename", "w タブ検索  , 名前の変更")),
            (true, self.pick("% Split  \" Split down", "% 左右分割  \" 上下分割")),
            (split, self.pick("Arrow Go to pane  o Next", "矢印 ペイン移動  o 次")),
            (split, self.pick("z Zoom  x Close pane", "z 最大化  x 閉じる")),
            (split, self.pick("^Arrow Resize  E Even", "^矢印 大きさ  E 均等")),
            (split, self.pick("{ } Swap  Space Arrange", "{ } 入れ替え  Space 並べ方")),
            (split, self.pick("! To new tab  q Numbers", "! 別のタブに  q 番号")),
            (true, self.pick("[ Copy mode  ] Paste", "[ コピーモード  ] 貼り付け")),
        ];
        hints.into_iter().filter(|(shown, _)| *shown).map(|(_, hint)| hint).collect()
    }

    /// The same in one line, for a window without a sidebar.
    pub fn prefix_bar(self, prefix: &str) -> String {
        let keys = self.pick("press a key    ? All keys    esc Cancel", "続けてキーを押す    ? 全部のキー    esc やめる");
        format!("{prefix} …  {keys}")
    }

    /// While the panes show their numbers.
    pub fn number_hints(self) -> Vec<&'static str> {
        vec![self.pick("1-9 Go to pane", "1-9 番号のペインへ"), self.pick("esc Close", "esc 閉じる")]
    }

    /// While the renaming of a tab is under way.
    pub fn rename_hints(self) -> Vec<&'static str> {
        vec![
            self.pick("⏎ Rename  esc Cancel", "⏎ 決定  esc やめる"),
            self.pick("^U Clear", "^U 消す"),
            self.pick("Empty: automatic name", "空にすると自動の名前"),
        ]
    }

    /// While the list of `prefix_keys` is open.
    pub fn list_hints(self) -> Vec<&'static str> {
        vec![self.pick("↑↓ Scroll   esc Close", "↑↓ スクロール   esc 閉じる")]
    }

    /// The title of that list.
    pub fn prefix_keys_title(self, prefix: &str) -> String {
        self.pick(format!("Keys after {prefix}"), format!("{prefix} に続けて押すキー"))
    }

    /// All keys after the prefix and what they do. Two keys have a space
    /// between them.
    pub fn prefix_keys(self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("c", self.pick("New tab", "新しいタブ")),
            ("n p", self.pick("Next, previous tab", "次のタブ、前のタブ")),
            ("l", self.pick("The tab you were in before", "直前のタブ")),
            ("1-9 0", self.pick("Go to tab 1 to 9, 10", "1〜9番目、10番目のタブ")),
            ("w f", self.pick("Find a tab", "タブを探す")),
            (",", self.pick("Rename the tab", "タブの名前を変える")),
            ("&", self.pick("Close the tab", "タブを閉じる")),
            ("%", self.pick("Split side by side", "左右に分割")),
            ("\"", self.pick("Split stacked", "上下に分割")),
            (self.pick("Arrow", "矢印"), self.pick("Go to the pane in that direction", "その方向のペインへ")),
            ("o", self.pick("Next pane", "次のペイン")),
            (";", self.pick("The pane you were in before", "直前のペイン")),
            ("q", self.pick("Number the panes, to go to one", "番号を出してペインを選ぶ")),
            ("x", self.pick("Close the pane", "ペインを閉じる")),
            ("z", self.pick("Zoom the pane, and back", "ペインの最大化と、その取り消し")),
            ("{ }", self.pick("Swap with the previous, next pane", "前のペイン、次のペインと入れ替え")),
            ("!", self.pick("Move the pane to a tab of its own", "ペインを独立したタブに")),
            (self.pick("Ctrl+Arrow", "Ctrl+矢印"), self.pick("Move an edge of the pane", "ペインの境界を動かす")),
            (self.pick("Alt+Arrow", "Alt+矢印"), self.pick("The same, by 5", "境界を5ずつ動かす")),
            ("Space", self.pick("Next of the five layouts:", "次の並べ方。並べ方は次の5つ:")),
            ("Alt+1", self.pick("- side by side", "・左右に並べる")),
            ("Alt+2", self.pick("- stacked", "・上下に並べる")),
            ("Alt+3", self.pick("- a large one at the top", "・大きいペインを上に")),
            ("Alt+4", self.pick("- a large one on the left", "・大きいペインを左に")),
            ("Alt+5", self.pick("- tiled", "・タイル状")),
            ("E", self.pick("Make the panes the same size", "ペインの大きさをそろえる")),
            ("Ctrl+o", self.pick("Rotate the panes", "ペインの位置を順に送る")),
            ("[", self.pick("Copy mode: select and copy text", "コピーモード(文字を選んでコピー)")),
            ("]", self.pick("Paste", "貼り付け")),
            ("?", self.pick("This list", "この一覧")),
        ]
    }

    /// The last line of it: `prefix` twice.
    pub fn send_prefix(self, prefix: &str) -> String {
        self.pick(format!("Send {prefix} to the program"), format!("{prefix} をプログラムに送る"))
    }

    /// The same while the list of tabs or shells is open.
    pub fn switcher_hints(self) -> Vec<&'static str> {
        vec![
            self.pick("↑↓ Move   ⏎ Select", "↑↓ 選択   ⏎ 決定"),
            self.pick("esc Close", "esc 閉じる"),
        ]
    }

    /// The same while searching the scrollback.
    pub fn search_hints(self) -> Vec<&'static str> {
        vec![
            self.pick("⏎ Previous   ⇧⏎ Next", "⏎ 上へ   ⇧⏎ 下へ"),
            self.pick("esc Close", "esc 閉じる"),
        ]
    }

    /// The same in copy mode.
    pub fn copy_hints(self) -> Vec<&'static str> {
        vec![
            self.pick("Copy mode  esc Leave", "コピーモード  esc 終了"),
            self.pick("Space Select  ⏎ Copy", "Space 選択  ⏎ コピー"),
            self.pick("h j k l Move  w b Words", "h j k l 移動  w b 単語"),
            self.pick("0 $ Ends of the line", "0 $ 行頭、行末"),
            self.pick("^U ^D Half a page", "^U ^D 半ページ"),
            self.pick("g G Top, bottom", "g G 先頭、末尾"),
            self.pick("/ ? Search down, up", "/ ? 下へ、上へ検索"),
            self.pick("n N Next, previous", "n N 次、前の一致"),
        ]
    }

    /// The same while typing what to search for in copy mode.
    pub fn copy_search_hints(self) -> Vec<&'static str> {
        vec![self.pick("⏎ Search  esc Cancel", "⏎ 検索  esc やめる")]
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
pub fn state_words(state: BadgeState) -> &'static str {
    match state {
        BadgeState::NeedsInput => "needs waiting 入力待ち",
        BadgeState::Working => "working 作業中",
        BadgeState::Done => "done 完了",
        BadgeState::Idle => "",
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
                Lang::En.confirm_close(&names[..n], Closing::Window),
                format!("{en} Close the window?")
            );
            assert_eq!(
                Lang::Ja.confirm_close(&names[..n], Closing::Window),
                format!("{ja}ウィンドウを閉じますか?")
            );
        }
        assert_eq!(
            Lang::En.confirm_close(&names[..1], Closing::Tab("Fix it")),
            "“claude” is running. Close the tab “Fix it”?"
        );
        assert_eq!(
            Lang::Ja.confirm_close(&names[..1], Closing::Pane("Fix it")),
            "「claude」が実行中です。ペイン「Fix it」を閉じますか?"
        );
    }

    /// 25 characters fit in a sidebar of the usual width, and 9 in the
    /// narrowest one, where a longer word would be broken apart.
    #[test]
    fn english_key_hints_fit_the_sidebar() {
        let en = Lang::En;
        let mut lines = [
            en.switcher_hints(),
            en.search_hints(),
            en.prefix_hints(true),
            en.number_hints(),
            en.rename_hints(),
            en.list_hints(),
            en.copy_hints(),
            en.copy_search_hints(),
        ]
        .concat();
        for macos in [true, false] {
            lines.extend(en.key_hints(macos, true, true));
        }
        for hint in lines.iter().flat_map(|line| line.split("  ")) {
            assert!(hint.chars().count() <= 25, "{hint}");
            for word in hint.split(' ') {
                assert!(word.chars().count() <= 9, "{word} in {hint}");
            }
        }
    }

    #[test]
    fn hints_only_name_what_there_is() {
        for lang in [Lang::En, Lang::Ja] {
            for macos in [true, false] {
                let all = lang.key_hints(macos, true, true);
                let few = lang.key_hints(macos, false, false);
                assert_eq!((all.len(), few.len()), (7, 4));
                assert!(few.iter().all(|hint| all.contains(hint)));
            }
        }
    }

    /// The list of keys names every key there is, and no other.
    #[test]
    fn the_list_of_keys_is_complete() {
        use crate::prefix::Press;
        let listed: Vec<&str> =
            Lang::En.prefix_keys().iter().flat_map(|(keys, _)| keys.split(' ')).collect();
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
        for lang in [Lang::En, Lang::Ja] {
            let (all, few) = (lang.prefix_hints(true), lang.prefix_hints(false));
            assert_eq!((all.len(), few.len()), (13, 8));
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
