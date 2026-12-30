//! Files that the user drags onto the window from another program: their paths go to the
//! program in the pane that they are dropped on, as if the user had pasted them. Enter is
//! the user's to press.
//!
//! winit tells about each file on its own, first when they come over the window and again
//! when they are let go, but says nothing in between, and not where the mouse is. So
//! yagura asks for that itself (see `pointer`) as long as there are files over the window,
//! and shows which pane they would go to. Those of one drop all come before the loop waits
//! again, so that is when they are taken in, all of them or none.
//!
//! Each path is a paste of its own, with a space after it. In a shell they are the words of
//! one line then, and the user can go on typing. Codex takes a paste for an image only if
//! there is nothing else in it, and so did Claude Code for a while.
//!
//! A file may be gone as soon as it is dropped, and then this is the only chance to have it
//! (see `copies`). That is why files are not turned away because something is open over the
//! panes, or because a tab is being renamed. All that ends without an effect.

use std::fs::File;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::{WinState, paste_each};
use crate::canvas::Canvas;
use crate::drag::{draw_zone, holds, pane_under};
use crate::pane::Rect;
use crate::quote::{Reader, Useless};
use crate::theme::{Hue, Theme};
use crate::{copies, diag, pointer};

/// How often the system is asked where the mouse is.
const LOOK: Duration = Duration::from_millis(16);

/// How long yagura says why it has not taken files, after they were let go.
const TOLD: Duration = Duration::from_secs(4);

/// How long files are still expected to be dropped after the mouse is back.
const OVERDUE: Duration = Duration::from_secs(1);

/// Why files cannot be dropped here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unfit {
    /// Its name could do something in a terminal.
    Name,
    /// The shell in the pane has no path for it.
    Elsewhere,
    /// It will be gone, and yagura has not been able to make a copy.
    TooLarge,
    Gone,
}

impl From<Useless> for Unfit {
    fn from(useless: Useless) -> Self {
        match useless {
            Useless::Name => Self::Name,
            Useless::Elsewhere => Self::Elsewhere,
        }
    }
}

struct Arrival {
    path: PathBuf,
    /// Open since before it was gone, if it is one of those.
    held: Option<File>,
}

impl Arrival {
    fn new(path: PathBuf) -> Self {
        let held = copies::is_fleeting(&path).then(|| copies::hold(&path)).flatten();
        Self { path, held }
    }

    /// The path to give away: its own, or that of a copy.
    fn settle(&self) -> Result<PathBuf, Unfit> {
        if !copies::is_fleeting(&self.path) {
            return Ok(self.path.clone());
        }
        let Some(file) = &self.held else {
            // A folder, or something else that is not copied.
            return if self.path.exists() { Ok(self.path.clone()) } else { Err(Unfit::Gone) };
        };
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        copies::keep(file, &name).map_err(|error| {
            diag::log(format_args!("cannot copy a file that was dropped: {error}"));
            match error.kind() {
                std::io::ErrorKind::FileTooLarge => Unfit::TooLarge,
                _ => Unfit::Gone,
            }
        })
    }
}

pub struct Incoming {
    /// Over the window, in the hand of the user.
    over: Vec<Arrival>,
    /// Let go.
    dropped: Vec<Arrival>,
    /// The pane they go to.
    pane: u64,
    unfit: Option<Unfit>,
    /// When to ask again where the mouse is, or to stop saying that nothing was taken.
    due: Instant,
    /// Since when the mouse belongs to yagura again.
    back: Option<Instant>,
}

impl Incoming {
    fn new(pane: u64, due: Instant) -> Self {
        Self { over: vec![], dropped: vec![], pane, unfit: None, due, back: None }
    }
}

/// What is shown of it.
#[derive(Clone, PartialEq, Debug)]
pub struct Landing {
    /// The frame of the pane.
    zone: Rect,
    /// Of its project.
    color: Hue,
    /// What letting go does, or why it does nothing.
    text: &'static str,
    fits: bool,
}

impl Landing {
    pub fn draw(&self, theme: &Theme, c: &mut Canvas) {
        c.next_layer();
        draw_zone(self.zone, self.text, self.fits, true, theme.tint(self.color), theme, c);
    }
}

impl WinState {
    /// The user has dragged this file over the window, perhaps together with others.
    pub fn file_comes(&mut self, path: PathBuf) {
        // With X11, winit may say it more than once.
        let over = self.incoming.as_ref().map_or(&[][..], |incoming| &incoming.over);
        if over.iter().any(|file| file.path == path) {
            return;
        }
        let pane = self.pane_for_files(None);
        let due = Instant::now() + LOOK;
        let incoming = match &mut self.incoming {
            Some(incoming) if !incoming.over.is_empty() => incoming,
            // It may still say why the last ones were not taken.
            old => old.insert(Incoming::new(pane, due)),
        };
        incoming.over.push(Arrival::new(path));
        self.judge_files();
        self.window.request_redraw();
    }

    /// The user has taken them away again.
    pub fn files_leave(&mut self) {
        if self.incoming.take_if(|incoming| !incoming.over.is_empty()).is_some() {
            self.window.request_redraw();
        }
    }

    /// The mouse has moved over the window. As long as another program drags something, only
    /// that one is told so. So the files have been let go, which winit may say a little
    /// later, or that program has ended without a word.
    pub fn mouse_is_back(&mut self) {
        if let Some(incoming) = &mut self.incoming {
            incoming.back.get_or_insert_with(Instant::now);
        }
    }

    /// The user has let go of this file. If it is about to be gone, there is no time to
    /// wait for the others.
    pub fn file_dropped(&mut self, path: PathBuf) {
        let last = self.incoming.as_ref().filter(|incoming| !incoming.over.is_empty());
        let pane = self.pane_for_files(last.map(|incoming| incoming.pane));
        let incoming = self.incoming.get_or_insert(Incoming::new(pane, Instant::now()));
        if incoming.dropped.is_empty() {
            incoming.pane = pane;
        }
        let mut file = Arrival::new(path);
        if file.held.is_none()
            && let Some(before) = incoming.over.iter_mut().find(|before| before.path == file.path)
        {
            file.held = before.held.take();
        }
        incoming.dropped.push(file);
    }

    /// Whenever the loop is about to wait. Takes in what was dropped, and follows the mouse
    /// with what was not.
    pub fn receive_files(&mut self, now: Instant) {
        let Some(incoming) = &mut self.incoming else { return };
        if !incoming.dropped.is_empty() {
            self.take_files(now);
        } else if incoming.over.is_empty() {
            if incoming.due <= now {
                self.incoming = None;
                self.window.request_redraw();
            }
        } else if incoming.back.is_some_and(|since| now >= since + OVERDUE) {
            self.files_leave();
        } else if incoming.due <= now {
            incoming.due = now + LOOK;
            let last = incoming.pane;
            let pane = self.pane_for_files(Some(last));
            if pane != last {
                self.incoming.as_mut().expect("it was just there").pane = pane;
                self.judge_files();
                self.window.request_redraw();
            }
        }
    }

    /// When to call [`Self::receive_files`] again, even if nothing happens until then.
    pub fn files_due(&self) -> Option<Instant> {
        self.incoming.as_ref().map(|incoming| incoming.due)
    }

    /// The pane that the mouse is on. For files, the edge around the panes belongs to the
    /// nearest one, and everything else to the focused one. `last`: the one it was before.
    fn pane_for_files(&self, last: Option<u64>) -> u64 {
        let tab = &self.tabs[self.active];
        let last = last.filter(|id| tab.pane(*id).is_some() && tab.shows(*id));
        let Some((x, y)) = pointer::position(&self.window) else {
            return last.unwrap_or(tab.active_pane);
        };
        let at = (x as f32, y as f32);
        let areas = self.areas();
        if !holds(areas.window, at) {
            // A hand that lets go may already be on its way.
            return last.unwrap_or(tab.active_pane);
        }
        if !holds(areas.main, at) {
            return tab.active_pane;
        }
        let area = self.content_rect();
        let x = at.0.clamp(area.x, area.x + (area.w - 1.0).max(0.0));
        let y = at.1.clamp(area.y, area.y + (area.h - 1.0).max(0.0));
        let (parts, _) = self.active_layout();
        // Between two panes, it is the last one as long as that is not clear.
        let pane = pane_under(&parts, (x, y), last, self.gfx.metrics().px(6.0));
        pane.map_or(last.unwrap_or(tab.active_pane), |(id, _)| id)
    }

    /// What reads the paths in that pane.
    fn reader(&self, pane: u64) -> Reader {
        #[cfg(windows)]
        {
            let tab = &self.tabs[self.active];
            let pane = tab.pane(pane).unwrap_or(tab.focused());
            let runs = crate::procinfo::name_of(pane.session.foreground_pid());
            match Reader::on_windows(&pane.profile.kind, runs.as_deref()) {
                Reader::Wsl(None) => Reader::Wsl(crate::shell::default_distro()),
                reader => reader,
            }
        }
        #[cfg(not(windows))]
        {
            let _ = pane;
            Reader::Unix
        }
    }

    /// Finds out whether what is over the window can be dropped where it is.
    fn judge_files(&mut self) {
        let Some(incoming) = &self.incoming else { return };
        let reader = self.reader(incoming.pane);
        let unfit = incoming.over.iter().find_map(|file| match reader.quote(&file.path) {
            Err(useless) => Some(useless.into()),
            Ok(_) if file.held.as_ref().is_some_and(copies::is_too_large) => Some(Unfit::TooLarge),
            Ok(_) => None,
        });
        self.incoming.as_mut().expect("it was just there").unfit = unfit;
    }

    fn take_files(&mut self, now: Instant) {
        let Some(Incoming { dropped, pane, .. }) = self.incoming.take() else { return };
        self.window.request_redraw();
        // It may have ended in between, and nobody has seen that they would go elsewhere.
        let tab = &self.tabs[self.active];
        if tab.pane(pane).is_none() || !tab.shows(pane) {
            return;
        }
        match self.texts_of(&dropped, pane) {
            Ok(texts) => {
                // A word that is being composed is still there for the input method.
                let composing = self.preedit.take();
                self.put_aside();
                self.preedit = composing;
                self.focus_pane(pane);
                paste_each(self, &texts);
                // What comes next is most likely something to type.
                if !self.focused {
                    self.window.focus_window();
                }
            }
            Err(unfit) => {
                diag::log(format_args!("files that were dropped are not taken: {unfit:?}"));
                let told = Incoming { unfit: Some(unfit), ..Incoming::new(pane, now + TOLD) };
                self.incoming = Some(told);
            }
        }
    }

    fn texts_of(&self, files: &[Arrival], pane: u64) -> Result<Vec<String>, Unfit> {
        let reader = self.reader(pane);
        // Nothing is copied for a drop that is refused.
        for file in files {
            reader.quote(&file.path)?;
        }
        files.iter().map(|file| Ok(reader.quote(&file.settle()?)? + " ")).collect()
    }

    /// For the picture of the window.
    pub fn landing(&self) -> Option<Landing> {
        let Incoming { pane, unfit, over, .. } = self.incoming.as_ref()?;
        let (parts, _) = self.active_layout();
        let (_, part) = parts.into_iter().find(|(id, _)| id == pane)?;
        Some(Landing {
            zone: self.frames().frame(part),
            color: self.tabs[self.active].pane(*pane)?.seen.color,
            text: match unfit {
                Some(unfit) => self.lang.unfit(*unfit),
                None => self.lang.insert_paths(over.len()),
            },
            fits: unfit.is_none(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::tests::{SIZES, check, draw};
    use crate::lang::Lang;

    #[test]
    fn what_a_drop_does_fits_every_pane() {
        for lang in [Lang::En, Lang::Ja] {
            for (w, h) in SIZES {
                for scale in [1.0, 2.0] {
                    for part in [1.0, 0.5, 0.2] {
                        for (text, fits) in [
                            (lang.insert_paths(1), true),
                            (lang.insert_paths(2), true),
                            (lang.unfit(Unfit::Name), false),
                            (lang.unfit(Unfit::Elsewhere), false),
                            (lang.unfit(Unfit::TooLarge), false),
                            (lang.unfit(Unfit::Gone), false),
                        ] {
                            let picture = draw(w, h, scale, |area, theme, c| {
                                let zone = Rect { w: area.w * part, h: area.h * part, ..area };
                                Landing { zone, color: Hue::Project(1), text, fits }.draw(theme, c);
                            });
                            check(&picture, w, scale);
                            assert!(picture.hits.is_empty(), "it is not for clicks");
                        }
                    }
                }
            }
        }
    }
}
