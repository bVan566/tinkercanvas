//! What is playing, in whichever application Windows' own media controls
//! would act on, and the buttons to control it.
//!
//! Applications answer these requests themselves, and some take their time, so
//! a thread of its own asks them. Windows says when something changes.

use engine::log;
use engine::widgets::wake;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::Result;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub can_toggle: bool,
    pub can_go_back: bool,
    pub can_skip: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Previous,
    Toggle,
    Next,
}

enum Ask {
    /// The title or the state of what is playing changed.
    Look,
    /// Another application is the one to control.
    Session,
    Press(Button),
    Quit,
}

/// Follows what is playing until dropped.
pub struct Media {
    ask: Sender<Ask>,
    state: Arc<Mutex<Option<State>>>,
}

impl Media {
    pub fn start() -> Option<Self> {
        let (ask, asked) = channel();
        let state = Arc::new(Mutex::new(None));
        let (theirs, news) = (state.clone(), ask.clone());
        std::thread::Builder::new()
            .name("media".into())
            .spawn(move || unsafe {
                // Undone only if it was done: S_OK, or S_FALSE when the thread had it already.
                let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
                if let Err(e) = follow(&asked, &news, &theirs) {
                    log!("media controls are not available: {e}");
                }
                if com {
                    CoUninitialize();
                }
            })
            .ok()?;
        Some(Self { ask, state })
    }

    /// `None` when nothing is playing or paused.
    pub fn state(&self) -> Option<State> {
        self.state.lock().unwrap().clone()
    }

    pub fn press(&self, button: Button) {
        let _ = self.ask.send(Ask::Press(button));
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        let _ = self.ask.send(Ask::Quit);
    }
}

/// The application being followed, and the requests to be told of its changes.
struct Player {
    session: Session,
    properties: i64,
    playback: i64,
}

impl Player {
    fn follow(manager: &Manager, news: &Sender<Ask>) -> Result<Self> {
        let session = manager.GetCurrentSession()?;
        let (a, b) = (news.clone(), news.clone());
        let properties = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = a.send(Ask::Look);
            Ok(())
        }))?;
        let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = b.send(Ask::Look);
            Ok(())
        }))?;
        Ok(Self { session, properties, playback })
    }

    fn state(&self) -> Result<State> {
        let about = self.session.TryGetMediaPropertiesAsync()?.join()?;
        let playback = self.session.GetPlaybackInfo()?;
        let controls = playback.Controls()?;
        Ok(State {
            title: about.Title()?.to_string(),
            artist: about.Artist()?.to_string(),
            playing: playback.PlaybackStatus()? == Status::Playing,
            can_toggle: controls.IsPlayPauseToggleEnabled()?
                || controls.IsPlayEnabled()?
                || controls.IsPauseEnabled()?,
            can_go_back: controls.IsPreviousEnabled()?,
            can_skip: controls.IsNextEnabled()?,
        })
    }

    fn press(&self, button: Button) -> Result<bool> {
        match button {
            Button::Previous => self.session.TrySkipPreviousAsync(),
            Button::Toggle => self.session.TryTogglePlayPauseAsync(),
            Button::Next => self.session.TrySkipNextAsync(),
        }?
        .join()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.properties);
        let _ = self.session.RemovePlaybackInfoChanged(self.playback);
    }
}

fn follow(asked: &Receiver<Ask>, news: &Sender<Ask>, state: &Mutex<Option<State>>) -> Result<()> {
    let manager = Manager::RequestAsync()?.join()?;
    let news_of_session = news.clone();
    let token = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = news_of_session.send(Ask::Session);
        Ok(())
    }))?;
    let mut player = Player::follow(&manager, news).ok();
    loop {
        let now = player.as_ref().and_then(|p| p.state().ok());
        if std::mem::replace(&mut *state.lock().unwrap(), now.clone()) != now {
            wake();
        }
        let Some(first) = asked.recv().ok() else { break };
        let (mut presses, mut again, mut quit) = (Vec::new(), false, false);
        for ask in std::iter::once(first).chain(asked.try_iter()) {
            match ask {
                Ask::Look => {}
                Ask::Session => again = true,
                Ask::Press(b) => presses.push(b),
                Ask::Quit => quit = true,
            }
        }
        if let Some(p) = &player {
            for b in presses {
                if let Err(e) = p.press(b) {
                    log!("{b:?} was not taken by the player: {e}");
                }
            }
        }
        if quit {
            break;
        }
        if again {
            drop(player.take());
            player = Player::follow(&manager, news).ok();
        }
    }
    drop(player);
    manager.RemoveCurrentSessionChanged(token)
}
