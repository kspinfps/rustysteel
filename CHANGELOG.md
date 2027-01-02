# Changelog

Versions follow [Semantic Versioning](https://semver.org). Before 1.0 a new minor version may change how things work.

## [Unreleased]

### Fixed
- After repeated delays, the shared microphone can queue up to one extra period to reduce gaps in other apps. The session log shows how often it raised the target.

## [0.13.22] - 2027-01-02

### Added
- The window, tray menu and notifications are available in Turkish. Choose it on the first start or under Settings > General.

### Fixed
- Reduce the risk that a late sound packet makes every channel drop out.
- After a gap caused by heavy load, the sound gets a longer queue instead of breaking again and again.
- Updates started from the window reopen it after restarting; tray updates remain in the tray and keep their usual notification. While the installer is running, another update cannot overwrite the original restart choice. The fix applies to updates started after installing this version.

### Changed
- The existing microphone health log now records shared-mode render wake intervals, their longest duration and the number at least 1.5 times the nominal period. These are diagnostic observations, not underrun counts or a fix for virtual microphone glitches. Audio processing and scheduling are unchanged by the diagnostics.

## [0.13.21] - 2027-01-02

### Fixed
- Dropping files onto the Soundboard works in every language, and after a failed status check the Soundboard says that it does not know the microphone status and keeps Stop available. Removing a sound also stops it when a key has just started it again.
- Clip changes that could not be saved are kept and tried again, also after leaving the clip. Saving a trim, sharing and exporting wait for them, a trim whose texts could not be written says so, and a clip whose details cannot be read can still be shared as a file. When a new file takes the place of a clip, none of the old changes go to it, nothing of the old one is dragged, copied, opened or exported any more, and an open editor of the old one closes and says so. A delete of the old one that ends later leaves the new one, its waiting changes and its place in the list as they are.
- Devices with unreadable name or adapter metadata are no longer selected as real microphones, reducing the risk of virtual microphone feedback. An untracked default with unknown metadata is preserved rather than overwritten.

## [0.13.20] - 2027-01-01

### Fixed
- Automatic clip retention verifies the identity of each newly recorded automatic clip before moving it to the Recycle Bin. Clips from older versions without recorded identity, and files no longer matching the recorded identity, size or modification time, are kept; they can still be removed manually.
- Screen capture pauses when an exclusion policy applies but the foreground process cannot be identified. A reused window handle is checked against its new process ID.
- The Master device display updates when its active primary output changes, even if all channels keep their individual routes.
- Uninstall stops before deleting the program if shutdown or a recorded audio recovery cannot be confirmed, preserving the recovery executable.
- A failed Windows startup registration no longer silently commits the new preferences. The app attempts to restore affected registry values and reports a rollback failure rather than hiding it.

## [0.13.19] - 2027-01-01

### Changed
- Audio device settings show preferred devices, backups, automatic choices, excluded devices and actual active routes, with labeled priority and permission controls.

### Fixed
- Switching the window language keeps a covered, themed transition until the saved language and settings are ready. Failed saves or reloads leave a clear way to retry instead of flashing mixed text or hiding controls.

## [0.13.18] - 2027-01-01

### Fixed
- Switching presets during a save preserves the last edit to each preset. Reset, Copy, Delete, Rename, and Export respect pending changes, and copying a preset no longer overrides a newer selection. This fixes reproducible preset-edit ordering issues; intermittent Chat audio clarity still needs real-world feedback.

## [0.13.17] - 2027-01-01

### Fixed
- The peak limiter keeps its gain from one wave to the next, so very loud or boosted voices, deep ones most of all, sound less rough.
- The shared microphone output writes on wake to reduce gaps caused by overslept write deadlines. This trades some shared-mode latency for continuity (about one or two output periods in synthetic scheduling checks); exclusive mode is unchanged. The Mic page warns when Windows cannot select the echo cancellation reference. Real-device validation is still pending.
- The clip editor rests while it is paused or hidden, playing on past the end of a trim works, and the Clips list no longer builds itself again for every selection.
- Game profiles on Home recover after a preset load error, ignore stale redraws when switching quickly, keep the selected profile if removal fails, and release removed icon URLs.
- During import, an unreadable Sonar preset is no longer selected, so a later import can select a working one.
- A replacement sound channel is now recorded even when the default devices stay the same, so it is cleaned up after an exit or a crash.
- With a large Windows text size or on a small screen, the bar for selected clips and the buttons and side panel of the clip editor are no longer cut off or covered.
- Montage and clip settings stay scrollable in short windows; keyboard focus on clips clears the sticky library and selection bars.

## [0.13.16] - 2026-12-31

### Fixed
- Smooth incoming Chat voice cleaner transitions without delaying the audio or changing impact detection. This addresses abrupt changes when the cleaner switches state, not sustained muffled voice.

## [0.13.15] - 2026-12-31

### Fixed
- Hear yourself stops immediately when leaving the Mic tab or Audio page, reverts if switching on fails, and no longer polls while hidden.
- Sliders and pickers revert at once when a save fails, stay steady while dragging or typing, and refuse non-numeric typed values.
- Failed preset saves reload the real preset, invalid EQ numbers are ignored, and the voice changer updates its shortcut and lets you retry a failed voice list.

## [0.13.14] - 2026-12-31

### Fixed
- AI noise cancelling no longer brings back a trace of the previous voice after silence.
- Switching microphone noise filters no longer drops the end of a packet.
- Microphone errors on the Mic page are now shown in full with a button to open Audio settings, instead of being cut off.
- The microphone boost readout in the mixer stays on one line at the smallest window size.

The noise-filter fixes were verified using generated audio; they do not establish a fix for sustained microphone crackling.

## [0.13.13] - 2026-12-31

### Changed
- Simplified the Moments Capture menu around a single Record Screen / Stop & Save action. Remove the temporary desktop buffer button; automatic game/desktop clips and the Save Clip shortcut remain available.
- Show a single local thumbnail for the selected display automatically on menu open or screen selection. No preview polling, disk image files, or previews during full video recording; clear obsolete results when the source changes or the menu closes.

### Fixed
- Correct the active recording panel's background, visual hierarchy, and redundant recording labels. Keep the recording and saving states clear in dark and light themes and on small windows.

## [0.13.12] - 2026-12-31

### Fixed
- Failed virtual-device installation now rolls back only newly created devices; existing working channels and unreadable recovery metadata are preserved. Propagate device enumeration errors and release owned COM strings.
- Account for complete physical microphone packets through the DSP pipeline, reset stale exclusive-mode timing and gain when reopening, and fail closed on unavailable gain metadata. In a synthetic latency regression test, startup underruns decreased from three to zero.
- Bound replay-ring memory and reject pathological encoder output without keyframes. Detach bounded manual-recording batches so a running writer cannot pin the newest replay allocation; verified long checked recording and playable synthetic H.264/AAC output. Stop producers promptly on explicit stop and privacy boundaries, preserve timestamp-safe trailing sound at natural game end, and safely recover old partial clips without replacing other files.
- Preserve user configuration and recovery metadata on failed writes. Revalidate clip identity and current notes before automatic retention cleanup; protect presets and sticker references when metadata is incomplete.
- Drain pending settings, preset and clip edits on close or language change; correct rejected-toggle display, stop live microphone monitoring when the window becomes hidden, and keep capture status and focus accurate without extra polling.
- Retry blocked capture only on explicit request, preserve a retiring recorder's original timeout budget, and serialize audio-device changes safely. Bound temporary native media workers, balance COM/media resources, and retain export ownership until child exit. Preserve old and newly completed files when replacement fails.

### Changed
- Run a smoke test on the exact release installer before signing, with a bounded timeout and checksum verification.
- Expanded synthetic regression coverage, including allocation bounds, microphone timing, recording boundaries, configuration recovery, and cancellation/replacement. Physical audio, actual gameplay FPS and specific device behavior require real-world validation.

## [0.13.11] - 2026-12-31

### Added
- Record Screen and Stop & Save in Moments record a full desktop video to an MP4 file, separately from the existing replay-clip buffer and shortcut. Uses the selected monitor and clip microphone, reuses the single video capture encoder, and streams to disk with bounded memory, a one-hour limit and free-space protection. Recordings interrupted by a crash can be recovered on startup when a valid checkpoint is present.
- Preview screens shows small, one-time monitor thumbnails on request to help identify displays. Previews are never polled or saved separately, and are cleared when hidden or when a capture transition begins.

### Changed
- During a full recording, the recording duration and Stop & Save remain visible, including on smaller windows. Ordinary Start/Stop Desktop Capture and Alt+S continue to operate the rolling clip buffer.
- Privacy boundaries, source switches and uncertain or unavailable devices stop or refuse manual recording safely; the UI reports saving, partial recovery or failure explicitly.

## [0.13.10] - 2026-12-31

### Added
- Select the screen and clip microphone directly in the Moments Capture menu or in Settings. Windows default input retains its existing behavior; an explicitly selected, disconnected microphone never silently falls back to a different device. The capture microphone is independent of the Sonar microphone configuration.

### Changed
- Changing a capture source warns that unsaved buffered clips may be discarded; switching screens ends temporary desktop capture. Start/Stop remains a rolling-buffer control and the configured clip shortcut saves clips as before.

### Fixed
- The Capture source picker reports when an explicitly selected microphone is unavailable or reconnects rather than substituting another device.

## [0.13.9] - 2026-12-31

### Added
- Compare a new Studio Voice correction against the current tuning using the same local test sample, then apply or discard it explicitly. Existing tuning remains unchanged until you apply a new one.

### Changed
- The Mic page shows the base preset and personalized voice correction separately, including its active state and gain. Enable or disable saved tuning directly on the Preset page without changing the base preset.

### Fixed
- Ordinary microphone recording and monitor settings remain separate from voice-calibration audition. Stale calibration actions and disconnected routes cannot overwrite an existing saved tuning.

## [0.13.8] - 2026-12-31

### Changed
- The Capture picker has a clearly visible Start/Stop button in both themes, shows whether the rolling buffer is ready, waiting or unavailable, and explains what resumes after temporary desktop capture. No extra preview or encoder is running.
- The microphone track and mute in clips are separate controls. Muting affects new microphone audio without discarding the earlier buffer; changing the track restarts the buffer. The clip hotkey and picker now share the same mute state.

### Fixed
- Smooth microphone input discontinuities and the edges of underruns without adding buffered samples. Keep a learned stable audio period for the same device route instead of retrying an unstable short period on each call. Native audio formats are validated before reading them as floats.
- The rolling clip buffer reports readiness only after a keyframe is stored; source changes, exclusions and restarts clear stale readiness. The save button no longer implies a clip can already be saved while the encoder is starting.
- Microphone session diagnostics distinguish input discontinuities, truncated packets, late writes, and output underruns without storing audio.


## [0.13.7] - 2026-12-31

### Changed
- Master volume scales playback channels proportionally, keeping their relative mix. Raising a channel past Master raises Master without moving the other channels. Microphone remains independent. Raising Master from zero restores all playback channels at the new Master level.
- The Link switch is removed. Previous linked-volume preferences are ignored; individual sliders and volume-key bindings always control their own channel.
- Mixer volume shortcuts show their direction and whether a key has been assigned. Empty application lists are visually secondary.

### Fixed
- Opening the window from the tray starts with the correct theme and waits for the first render, with a bounded fallback if startup stalls.
- Rapid mixer edits and failed endpoint updates preserve consistent volume state and recover from partial writes.


## [0.13.6] - 2026-12-31

### Added
- English and Vietnamese interface languages, including tray notifications and Settings. On the first start, the supported Windows display language is selected by default; you can choose another and change it later under Settings > General. Existing installations keep English until you choose otherwise. The installer and technical diagnostics remain in English.
- An accessible refresh button beside Install in Settings > Updates & Help, so you can check for a newer version without installing the update already downloaded.

### Changed
- Settings is organised into General, Audio, Capture, Shortcuts, and Updates & Help, with remembered navigation and independent device loading. Existing capture and audio preferences stay in place. The About section credits the maintainer and contributors.
- Game presets now switch as soon as you bring a game to the front. Thanks to [kspinfps](https://github.com/kspinfps) for this improvement.

### Fixed
- A failed refresh keeps the previously verified update ready to install; a stale installation confirmation cannot silently install a different version.
- Changing interface language saves pending settings and clip edits before refreshing the window; the audio and capture processes keep running.

## [0.13.5] - 2026-12-31

### Added
- Open the capture status in Moments to start or stop temporary desktop capture. Keep using your save-clip shortcut; starting or stopping does not write a video or change automatic capture preferences.

### Fixed
- Enable both game and desktop recording to keep one continuous selected-screen buffer across Alt+Tab. Game-only still records the game window. Explicitly excluded foreground programs stop screen capture, and a disconnected selected monitor no longer silently falls back to another display.
- The configured save-clip shortcut has a compatibility path while its recorded game has focus, without repeating saved clips or installing a keyboard hook.
- Automatic clips still follow League of Legends on the selected screen. VALORANT automatic clips in combined screen capture require the game to fill that screen; game-only capture keeps its existing behavior.

## [0.13.4] - 2026-12-31

### Fixed
- Game recording and desktop recording are independent, with a shared pause switch. When both are enabled, switching out of a game follows the foreground to the desktop; switching back returns to game capture. Each source starts a fresh clip buffer. Game-only recording does not capture the desktop.
- Restore Sonar is offered when uninstalling SteelSeries GG removes the virtual channels, even if Master still plays on a physical device. RustySteel keeps a complete driver backup, warns if it is missing, and restores through an explicit Windows permission prompt without requiring Steam.

## [0.13.3] - 2026-12-31

### Fixed
- Playback faders already at the Master limit now follow it up and down, including after an upgrade. Independently set channel levels are restored without overshooting, and the microphone stays independent.
- RustySteel checks for updates when its window is opened, including from the tray or Start menu. Rapid reopens share a cooldown, automatic checks wait until gameplay ends, and installation still requires confirmation.

## [0.13.2] - 2026-12-30

### Fixed
- Master now caps Game, Chat, Media and Aux without moving quieter sliders. Raising it restores the previous levels, even after a restart. The microphone stays independent.
- The RustySteel microphone on Steam devices now uses the Windows mixer to prevent loud digital noise.
- When Sonar repeatedly misses audio, RustySteel tries longer buffers and then the shared mixer. You can also turn on **Microphone compatibility mode** in Settings if your voice crackles.
- **Restore Sonar** uses the saved driver even when Steam is installed. RustySteel checks the replacement channels before removing its own devices, recognizes numbered Sonar adapters and pairs both microphone endpoints on the same adapter.
- If the GG download fails, RustySteel automatically tries an official SteelSeries CDN installer and verifies its publisher before opening it. If both attempts fail, the Audio page offers the official website and a retry.
- RustySteel now reports when Windows blocks the recorder or the executable is missing. It stops retrying until you request a restart. Check your antivirus history before trying again.
- Foreground VALORANT and League of Legends windows are recognized by executable name outside the usual game folders, including on PCs without GG profiles. Ignored games stay excluded.
- **Settings > About > Open logs** opens the current installation's log folder. The recording log now says when RustySteel starts watching for games.

## [0.13.1] - 2026-12-29

### Fixed
- The manual installer has an explicit welcome, install and finish wizard. Automatic updates stay silent.
- Finishing a manual installation or opening RustySteel from the Start menu opens the window immediately, instead of only starting in the tray. Automatic starts remain quiet.

## [0.13.0] - 2026-12-29

### Changed
- Volume keys no longer wait for the mixer to load preset lists and draw their previews.
- The Clips page opens faster when you have many clips.
- The microphone test and the soundboard stop checking for updates while the window is minimised, and refresh as soon as it comes back.
- Pages slide gently into view, mixer shortcuts fade in, and button presses and dialog backgrounds change more smoothly.

### Fixed
- The mixer tries the older Windows 10 audio policy interface when the newer one is unavailable. The interface fallback is verified on Windows 10 19045; actual playback and routing on LTSC 19044 still need confirmation.
- When the list of programs in the mixer cannot be loaded, the error is shown once instead of coming back every two seconds.
- The window uses less memory after you close Add a game.
- The mixer no longer uses more memory each time its channels change.
- Active speaker buttons in the surround ring, hovered delete items, and clip timeline channel names are easier to read.
- Long game, preset and clip names stay inside their boxes instead of wrapping out of the title bar or pushing controls off the page.
- Games added by hand keep their profile after a version folder changes if only one profile matches. An exact path always wins.
- A change made right after you switch presets now goes to the preset you see. Before, the settings of the preset you left could be saved into the new one, or the change was lost. A preset that could not be loaded is tried again a few times.

Thanks to [kspinfps](https://github.com/kspinfps) for the compatibility, performance, preset, and interface improvements in this release.

## [0.12.0] - 2026-12-28

### Changed
- **A red warning when Windows uses another device** than Game, Chat or Mic. Until now the Audio page only looked at the device for programs. It now looks at calls and the microphone too, names what goes past RustySteel, and marks the channel with a red sign. One click makes them the default again.

## [0.11.0] - 2026-12-28

### Added
- **Game, no delay.** Click a game on the Audio page and choose it: the game plays straight on your speakers or headphones, so RustySteel adds nothing to its delay. The Game slider and the mute button still work, and clips still have its sound. The equaliser and Spatial audio do not work for it. Many USB headsets have "Audio Home Theater Effects" of Windows, which add about 40 ms to every program that plays straight on them, more than the way through RustySteel takes. RustySteel notices that, tells you how to switch them off, and until then keeps the game on its channel.
- **Skip the microphone effects of Windows**, in Settings. Your voice arrives sooner, but the noise that they take out stays in.

### Changed
- **The microphone has half the delay.** From a real USB microphone to an app we now measure 21 to 26 ms instead of 45, and 38 to 40 ms instead of 73 with noise removal. It stays without gaps while a game keeps the whole processor busy.

## [0.10.0] - 2026-12-28

### Added
- **Find my fit.** Which of the 20 measured ears suits yours is now found by listening: RustySteel plays two of them at a time, you pick the clearer one, and after about a minute it is done. It is on the Audio page next to the test sounds, and in Settings.

### Changed
- The measured ears are called Standard and Fit 2 to Fit 20 instead of D1 and H20. Your choice stays.
- The page says when to leave Spatial audio off: in games that have their own 3D sound.
- Dialogs have the same space on every side, and their lists, switches and buttons end on one line.

## [0.9.1] - 2026-12-28

### Changed
- **SteelSeries GG is now the recommended way to the sound channels**, because its presets come along. Steam stays next to it, and is the quickest when it is on your PC already.
- When the driver and the presets of a fetched GG are here, RustySteel says so and offers to take the sound over. Nothing has to be set up in GG.
- After the switch you choose what happens to GG: keep it, or uninstall it. RustySteel opens the right list of Windows for either. When the uninstaller of GG has taken the channels along, one button brings them back.

### Fixed
- All 416 presets come from a fresh SteelSeries GG. 82 of them were left out until Sonar had been switched on there once.
- Without internet the app says so in words.
- An installer of GG that was closed or refused can be opened again, without a second download.
- Uninstalling RustySteel offers to remove the channels of Sonar, too, when they were only kept for RustySteel because GG is gone.

## [0.9.0] - 2026-12-28

### Added
- **Steam or SteelSeries GG, side by side.** A PC with neither sees both ways to get the sound driver, what each one costs and brings, and which one is recommended. With Steam alone the channels are one button away, and GG stays a choice for its presets. Who has GG, or had it, is not asked at all.
- **One program for your sound.** RustySteel says so when SteelSeries GG runs next to it, also while its window is closed, and tells you when GG still starts with Windows. A button opens the list of startup apps.

### Changed
- The presets of SteelSeries GG are copied on the first start without a question. GG keeps its own. When RustySteel has fetched GG for you, they come along, too.
- RustySteel starts with Windows as soon as it handles your sound. You can switch that off in Settings.

## [0.8.0] - 2026-12-28

SteelSeries GG is not needed any more.

### Added
- **Sound channels of our own.** RustySteel makes them with the signed sound drivers that Steam has on a PC: "RustySteel - Game", "Chat", "Media", "Aux" and "Microphone". One button, one question of Windows, nothing to download. The channels of Sonar work as before.
- Settings, Sound channels: **Make own channels** takes the place of the ones from SteelSeries GG, and **Remove** takes ours away. Volumes move along. The uninstaller offers the same.
- The start for new users knows PCs with and without Steam, and with and without SteelSeries GG.

### Changed
- The pages Sonar and Moments are now called **Audio** and **Clips**.
- **Less delay with headsets that bring effects of their own.** RustySteel plays past these effects now, as Sonar does. With the USB headset of the author the way of the Game channel went from about 69 ms to 25 ms.

### Fixed
- A channel that Windows is just removing is not taken for one that works.

## [0.7.0] - 2026-12-28

The first public version. It was called RustySteel GG before, and an older installation is updated in place, with its settings and clips.

### Added
- **A start for every PC.** RustySteel sees whether SteelSeries GG runs, is only installed, was uninstalled or was never there, and says what to do next. Without the sound channels it can fetch the official installer of SteelSeries GG, check who signed it, and keep a copy of the driver afterwards.
- **Updates.** Once a day, and only while no game runs, RustySteel looks for a new version and downloads it. It is checked against a signature, and you decide when it is installed.
- Presets of its own for people who bring none from Sonar.
- The installer gets WebView2 from Microsoft when Windows does not have it.

### Changed
- New name for the program, the installer and the folders of a new installation.
- No volume keys are set at the start.
- The C runtime is part of the program, so a fresh Windows needs nothing else.

### Removed
- Copying sounds from Soundpad. Files go onto the soundboard by dropping them there.
