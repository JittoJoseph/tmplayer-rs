//! The keys for playing and pausing, on the keyboard and on headphones, and the Control Center,
//! which shows what plays.

use std::ptr::NonNull;

use block2::RcBlock;
use crossbeam_channel::{Receiver, Sender};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSWorkspace, NSWorkspaceWillSleepNotification};
use objc2_foundation::{NSArray, NSDictionary, NSNotification, NSNumber, NSString};
use objc2_media_player::*;

use super::{Playing, Press};

const BACK: f64 = 10.0;
const ON: f64 = 30.0;

pub struct Media {
    say: Sender<Press>,
    hear: Receiver<Press>,
    wake: std::sync::Arc<dyn Fn() + Send + Sync>,
    asked: bool,
}

impl Media {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Media {
        let (say, hear) = crossbeam_channel::bounded(16);
        let m = Media { say, hear, wake: std::sync::Arc::new(wake), asked: false };
        let (say, wake) = (m.say.clone(), m.wake.clone());
        let sleeps = RcBlock::new(move |_: NonNull<NSNotification>| {
            let _ = say.try_send(Press::Pause);
            wake();
        });
        let seen = unsafe { NSWorkspace::sharedWorkspace().notificationCenter().addObserverForName_object_queue_usingBlock(Some(NSWorkspaceWillSleepNotification), None, None, &sleeps) };
        std::mem::forget(seen);
        m
    }

    pub fn pressed(&self) -> Option<Press> {
        let p = self.hear.try_recv().ok()?;
        log::debug!("pressed outside the window: {p:?}");
        Some(p)
    }

    fn on(&self, command: &MPRemoteCommand, press: impl Fn(&MPRemoteCommandEvent) -> Option<Press> + 'static) {
        let (say, wake) = (self.say.clone(), self.wake.clone());
        let call = RcBlock::new(move |e: NonNull<MPRemoteCommandEvent>| {
            let Some(p) = press(unsafe { e.as_ref() }) else { return MPRemoteCommandHandlerStatus::CommandFailed };
            let _ = say.try_send(p);
            wake();
            MPRemoteCommandHandlerStatus::Success
        });
        unsafe { command.addTargetWithHandler(&call) };
    }

    fn ask(&mut self) {
        if std::mem::replace(&mut self.asked, true) {
            return;
        }
        unsafe {
            let c = MPRemoteCommandCenter::sharedCommandCenter();
            for (command, press) in [
                (c.playCommand(), Press::Play),
                (c.pauseCommand(), Press::Pause),
                (c.stopCommand(), Press::Pause),
                (c.togglePlayPauseCommand(), Press::Toggle),
                (c.nextTrackCommand(), Press::Next),
                (c.previousTrackCommand(), Press::Previous),
            ] {
                self.on(&command, move |_| Some(press));
            }
            for (command, by) in [(c.skipBackwardCommand(), BACK), (c.skipForwardCommand(), ON)] {
                command.setPreferredIntervals(&NSArray::from_retained_slice(&[NSNumber::new_f64(by)]));
                self.on(&command, move |_| Some(Press::By(if by == BACK { -BACK } else { ON })));
            }
            self.on(&c.changePlaybackPositionCommand(), |e| {
                let to = e.downcast_ref::<MPChangePlaybackPositionCommandEvent>()?.positionTime();
                to.is_finite().then_some(Press::To(to.max(0.0)))
            });
        }
    }

    pub fn tell(&mut self, now: Option<&Playing>) {
        if now.is_some() {
            self.ask();
        } else if !self.asked {
            return;
        }
        unsafe {
            let c = MPRemoteCommandCenter::sharedCommandCenter();
            for command in [c.playCommand(), c.pauseCommand(), c.stopCommand(), c.togglePlayPauseCommand()] {
                command.setEnabled(now.is_some());
            }
            for command in [c.skipBackwardCommand(), c.skipForwardCommand()] {
                command.setEnabled(now.is_some());
            }
            c.changePlaybackPositionCommand().setEnabled(now.is_some_and(|p| p.duration > 0.0));
            c.nextTrackCommand().setEnabled(now.is_some_and(|p| p.next));
            c.previousTrackCommand().setEnabled(now.is_some_and(|p| p.previous));

            let center = MPNowPlayingInfoCenter::defaultCenter();
            let Some(p) = now else {
                center.setNowPlayingInfo(None);
                center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
                return;
            };
            let number = |n: f64| -> Retained<AnyObject> { NSNumber::new_f64(n).into_super().into_super().into_super() };
            let title: Retained<AnyObject> = NSString::from_str(&p.title).into_super().into_super();
            let kind: Retained<AnyObject> = NSNumber::new_usize(MPNowPlayingInfoMediaType::Video.0).into_super().into_super().into_super();
            let (names, values): (Vec<&NSString>, Vec<Retained<AnyObject>>) = [
                (MPMediaItemPropertyTitle, title),
                (MPNowPlayingInfoPropertyMediaType, kind),
                (MPMediaItemPropertyPlaybackDuration, number(p.duration)),
                (MPNowPlayingInfoPropertyElapsedPlaybackTime, number(p.time)),
                // Nothing but 0 stops its clock.
                (MPNowPlayingInfoPropertyPlaybackRate, number(p.rate)),
                (MPNowPlayingInfoPropertyDefaultPlaybackRate, number(1.0)),
            ]
            .into_iter()
            .unzip();
            center.setNowPlayingInfo(Some(&NSDictionary::from_retained_objects(&names, &values)));
            // A video that starts paused is only taken for one that plays when it is said to play.
            center.setPlaybackState(MPNowPlayingPlaybackState::Playing);
            if p.rate == 0.0 {
                center.setPlaybackState(MPNowPlayingPlaybackState::Paused);
            }
        }
    }
}
