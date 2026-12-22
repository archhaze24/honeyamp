# Yandex Music

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Sign-in, Home, library sync, likes and My Wave.

[Open the map](yandex.canvas)

### Y01

**Allow network access**

`:network on`

**Start** Network settings.

**Event** The user allows network requests.

**Response** The player lifts the global restriction. Individual plugin permissions still apply.

**Check** Blocking network access prevents requests for new catalog pages.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [network](commands.md#network) · [Settings](settings.md)

### Y02

**Connect a plugin catalog**

**Start** Plugin settings.

**Event** The user connects or refreshes a catalog.

**Response** The button label changes during the request. The package list appears after the response.

**Check** On failure, is network access enabled? The installed package stays in place.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog)

Motion without a recording · Label changes

### Y03

**Review Yandex Music**

**Start** Plugin catalog.

**Event** The user selects the package in the catalog.

**Response** The card slides up and shows the author, network access and player event permissions.

**Check** Cancel stops installation. A current package installed from a file needs no reinstall.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view.rs#L1021)

- Demo · [The Echo package checkbox clears before the countdown ends](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-package.gif)

### Y04

**Install Yandex Music**

`l → Enter`

**Start** Package review.

**Event** The user waits five seconds and confirms installation.

**Response** The button becomes available. The package appears under Installed after installation.

**Check** If the plugin is disabled, the user enables it under Installed.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog)

- Demo · [Echo installs without permissions and its technical details expand](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-install.gif)

### Y05

**Update from a file**

**Start** Installed plugin.

**Event** The user opens a newer `.hamp` file.

**Response** The player compares versions, shows permissions and offers an update.

**Check** Cancel keeps the current version. If the user installed the plugin from a file, later updates also use files.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account) · [Plugins](plugins.md)

- Demo · [Echo updates from a file after a countdown of five seconds](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-update.gif)

### Y06

**Keep the account signed in**

`Space · Enter`

**Start** Update review.

**Event** The user grants the new version account access.

**Response** After Update, the plugin keeps the account signed in if the user consented.

**Check** Without the check mark, the user enables the plugin again and signs in.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account)

### Y07

**Select Yandex Music**

**Start** Installed plugin.

**Event** The user chooses Yandex Music under Music source.

**Response** The tabs change while the current queue keeps playing.

**Check** Public browsing and search work when signed out. Personal pages prompt the user to sign in.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/main.rs#L517)

- Demo · [The sample service becomes the selected music source in Settings](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-source-select.gif)

### Y08

**Choose the start screen**

**Start** Yandex Music settings.

**Event** The user selects Home or Albums under Start screen.

**Response** The plugin changes the tab order in the source description.

**Check** Switching back to Home puts the home page first.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/main.rs#L517)

### Y09

**Start sign-in**

`:plugin honeyamp.yandex-music login`

**Start** Service page.

**Event** The user runs login in the palette.

**Response** First use opens the client form. A saved ID brings up a code. Unavailable storage triggers an error.

**Check** The code requires a Yandex client with device authorization. Registration alone grants no music access.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#account-sign-in) · [plugin](commands.md#plugin) · [Route 11](routes.md#route-11)

### Y10

**Register a client**

`Enter on Apply`

**Start** App registration.

**Event** The user enters the Client ID and confirms the endpoint.

**Response** The player saves the registration in system storage. A code card fades in.

**Check** The user provides a secret only if Yandex requires one. Replacing the registration ends the current session.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#account-sign-in)

- Demo · [A sample device code is copied and Open lights up before cancellation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/account-device.gif)

### Y11

**Copy the code**

`Enter · Copy`

**Start** Device code.

**Event** The user presses Enter on Copy.

**Response** The code goes to the clipboard. The outline moves to Open, the background turns yellow and the hint changes immediately.

**Check** The user returns to Copy to copy the code again.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#configuring-a-plugin-for-device-sign-in) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/background/device.rs#L138) · [Route 11](routes.md#route-11)

- Demo · [A sample device code is copied and Open lights up before cancellation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/account-device.gif)
- Demo · [Tab and Shift+Tab move between buttons in a simulated login and Esc cancels](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/account-tab.gif)

### Y12

**Open the browser**

`Enter · Open`

**Start** Copied code.

**Event** The user presses Enter again.

**Response** The default browser opens the Yandex confirmation page. The player waits for a response.

**Check** The user verifies the address and app name in the browser and restarts sign-in if the code expires.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#configuring-a-plugin-for-device-sign-in) · [Route 11](routes.md#route-11)

### Y13

**Authorize the app**

**Start** Yandex confirmation page.

**Event** The user enters the code in the browser and grants access.

**Response** The player shows Signed in when the service confirms access.

**Check** Denying access keeps the personal collection private.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#configuring-a-plugin-for-device-sign-in) · [Route 11](routes.md#route-11)

### Y14

**Cancel sign-in**

`Esc`

**Start** Device code.

**Event** The user presses Esc before sign-in completes.

**Response** The card fades out and focus returns to the service page.

**Check** Restarting sign-in requests a new code.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#configuring-a-plugin-for-device-sign-in) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/background/device.rs#L346) · [Route 11](routes.md#route-11)

- Demo · [Tab and Shift+Tab move between buttons in a simulated login and Esc cancels](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/account-tab.gif)
- Demo · [A sample device code is copied and Open lights up before cancellation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/account-device.gif)

### Y15

**Check the account**

`:plugin honeyamp.yandex-music check`

**Start** Account settings.

**Event** The user runs check.

**Response** The player reports account status without requesting a stream. A previous page error may persist until the user switches tabs.

**Check** A recognized account does not guarantee playback access.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#configuring-a-plugin-for-device-sign-in) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/main.rs#L517) · [plugin](commands.md#plugin) · [Route 11](routes.md#route-11)

### Y16

**Sign out**

`:plugin honeyamp.yandex-music logout`

**Start** Account settings.

**Event** The user runs logout.

**Response** The player clears the personal page and query but keeps the client registration.

**Check** The login command starts sign-in again with the saved registration.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#configuring-a-plugin-for-device-sign-in) · [plugin](commands.md#plugin)

### Y17

**Open Home**

`go`

**Start** Service page.

**Event** The user types go.

**Response** My Wave, recommendations and available collection sections fade in.

**Check** Empty sections stay hidden. Account access requires sign-in.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/library.rs#L291) · [view](commands.md#view) · [Route 11](routes.md#route-11) · [Route 13](routes.md#route-13)

Motion without a recording · Sections appear

### Y18

**Expand a section**

`Shift+A · Esc`

**Start** Service home.

**Event** The user presses Shift+A on a linked section.

**Response** The player opens the full list. Esc returns home.

**Check** Sections without a link have no button.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/library.rs#L291)

- Demo · [Shift+A shows every track in a section and Esc restores the results](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-show-all.gif)

### Y19

**Browse liked albums**

`ga`

**Start** Service page.

**Event** The user types ga.

**Response** The album grid appears. A heart shows on a focused or hovered cover.

**Check** An empty collection has no tracks to play.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/library.rs#L5) · [view](commands.md#view)

- Demo · [The album mark stays visible as focus moves to another cover](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-grid-focus.gif)

### Y20

**Browse liked artists**

`gr`

**Start** Service page.

**Event** The user types gr.

**Response** The player shows a grid of artists in the collection.

**Check** Selecting an artist opens the profile. Esc returns to the grid.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/library.rs#L5) · [view](commands.md#view)

### Y21

**Browse liked tracks**

`gf`

**Start** Service page.

**Event** The user types gf.

**Response** The list opens. The first queue batch contains up to 24 items.

**Check** Long collections load additional pages on demand.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/library.rs#L204) · [view](commands.md#view) · [Route 11](routes.md#route-11)

- Demo · [The outline moves along the rows and reverses direction](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-rows.gif)

### Y22

**Filter liked tracks**

`/ · ↑ ↓ · Enter · Tab · Esc`

**Start** Liked tracks.

**Event** The user types part of a title in the filter field.

**Response** Local matches appear first. New rows fade in as pages load.

**Check** Esc clears the filter. Tab transfers the same text to catalog search.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/filter.rs#L170) · [filter](commands.md#filter)

- Demo · [New matches fade in as they load and Esc clears the filter](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-filter.gif)

### Y23

**Browse personal playlists**

`gs`

**Start** Service page.

**Event** The user types gs.

**Response** The player loads the user's own playlists and liked playlists in two independent groups.

**Check** A personal playlist requires its owner's account.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/native.rs#L1274) · [view](commands.md#view)

### Y24

**View listening history**

`gh`

**Start** Service page.

**Event** The user types gh.

**Response** The player opens recent listening history for the current service.

**Check** Empty history leaves the page unchanged. Back returns to the previous page.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L1187) · [view](commands.md#view)

### Y25

**Browse public playlists**

`gu`

**Start** Service page.

**Event** The user types gu.

**Response** A playlist grid opens. The player saves the first nonempty page.

**Check** No sign-in is required. A network failure may bring up a saved copy.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/main.rs#L185) · [view](commands.md#view)

### Y26

**View a saved copy**

**Start** Public playlists.

**Event** The user returns offline or the server responds with 5xx.

**Response** If a copy exists, Saved copy appears with titles and no covers. Playback is unavailable.

**Check** Saved items cannot open or play. Without a copy, an error appears. The user refreshes the tab after reconnecting.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/cache.rs#L35) · [view](commands.md#view)

### Y27

**Search from the desktop**

`⌥+Space / Ctrl+Alt+Space`

**Start** Service page.

**Event** The user opens desktop search and types a query.

**Response** Available collection matches appear first. Catalog results arrive in batches.

**Check** Data saver prioritizes only the first collection page. Esc closes the window.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/library.rs#L37) · [search-popup](commands.md#search-popup)

- Demo · [Esc closes search in a separate window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-external-popup.gif)

### Y28

**Search the catalog**

`⌘/Alt+Shift+F → Enter`

**Start** Service page.

**Event** The user clicks the magnifying glass and submits a query.

**Response** Results appear in groups for tracks, albums, artists and playlists.

**Check** Empty groups stay hidden. Esc returns to the previous page.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/discovery.rs#L27) · [search](commands.md#search)

- Demo · [The search icon opens catalog results grouped by section](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-catalog.gif)

### Y29

**Expand a category**

`Shift+A`

**Start** Catalog results.

**Event** The user chooses Show All for a result group.

**Response** The player shows one result type and retains the original query.

**Check** Esc restores mixed results.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/main.rs#L185)

- Demo · [The same query switches between track and album results](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-categories.gif)

### Y30

**Limit the result type**

`track: · artist: · album: · playlist:`

**Start** Catalog search.

**Event** The user enters a prefix such as `track:piano`.

**Response** The service searches only the requested item type.

**Check** The service rejects empty queries and queries longer than 512 characters.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/main.rs#L324) · [search](commands.md#search)

### Y31

**Open a direct link**

`track:ID`

**Start** Catalog search.

**Event** The user pastes a Yandex link or types `track:` followed by a number.

**Response** The player opens the item. An album ID selects a specific release.

**Check** Short links are unsupported. Playlists require numeric owner and playlist IDs.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/main.rs#L185) · [search](commands.md#search)

### Y32

**Find a user's playlists**

`playlists:ID → Enter`

**Start** Catalog search.

**Event** The user types `playlists:` followed by a numeric profile ID.

**Response** The service returns the selected user's public playlists.

**Check** The profile ID must be numeric. The user opens their own private playlists with gs.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/main.rs#L185) · [search](commands.md#search)

### Y33

**Open an artist profile**

`Enter`

**Start** Liked artists.

**Event** The user opens an artist tile.

**Response** Popular songs, albums, guest appearances and similar artists fade in.

**Check** An unavailable release leaves the profile open. Esc returns to the grid.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/discovery.rs#L57) · [activate](commands.md#activate) · [open](commands.md#open)

- Demo · [The artist link opens the artist page and Back restores the track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-artist.gif)

### Y34

**View popular tracks**

**Start** Artist profile.

**Event** The user chooses Show All in the profile.

**Response** The artist's song list replaces the short section.

**Check** Esc returns to the profile.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/discovery.rs#L98)

### Y35

**View a track**

`l · Right click`

**Start** Full list.

**Event** The user presses l on an item.

**Response** The header and sections appear together with up to 75 release rows and 10 similar tracks.

**Check** The player searches the first eight release pages for the track and loads similar music separately.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/discovery.rs#L154) · [move](commands.md#move) · [open](commands.md#open) · [Music services](service.md)

- Demo · [The list returns and the third track reopens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-track.gif)

### Y36

**Like a result**

`Right click → Like`

**Start** Catalog results.

**Event** The user chooses Like in an item's menu.

**Response** After confirmation, the heart fills and the menu item changes. Guests see a sign-in prompt.

**Check** Failed confirmation must leave the like unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/library.rs#L114) · [like](commands.md#like)

- Demo · [A click removes a like and L restores it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-like.gif)

### Y37

**Remove a like**

`L`

**Start** Liked item.

**Event** The user presses L on a liked item.

**Response** The heart's fill fades after the service confirms the change.

**Check** If search offers only Like, the user removes the like in the corresponding collection section.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/library.rs#L102) · [like](commands.md#like)

- Demo · [A click removes a like and L restores it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-like.gif)

### Y38

**Unlike a playlist**

`Right click`

**Start** My playlists.

**Event** The user removes a like through another user's playlist menu.

**Response** The selected playlist's status changes after the service responds.

**Check** An owned playlist without like information has no such action.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/library.rs#L88) · [like](commands.md#like)

### Y39

**Like a history item**

`L`

**Start** Service history.

**Event** The user presses L and switches tabs.

**Response** The player updates matching items in other sections.

**Check** Pressing L again removes the like if the service supports that action.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/likes.rs#L15) · [like](commands.md#like)

- Demo · [A click removes a like and L restores it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-like.gif)

### Y40

**Play an album track**

`Enter`

**Start** Liked albums.

**Event** The user selects an album row and presses Enter.

**Response** The player fetches the specific release and starts playback.

**Check** Full playback depends on the account and track. The player skips previews.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/playback.rs#L170) · [activate](commands.md#activate) · [open](commands.md#open) · [Playback and audio](playback.md) · [Route 14](routes.md#route-14)

- Demo · [Playback starts in an expanded album panel in a narrow window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-album-play.gif)

### Y41

**Like the playing track**

`⌘/Alt+Shift+L`

**Start** Track playback.

**Event** The user likes the current song in the bottom bar.

**Response** The playing track's heart changes color and fill.

**Check** The service must provide the command.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/keymap.rs#L116) · [like-playing](commands.md#like-playing)

Motion without a recording · Heart fills

### Y42

**Load a long playlist**

**Start** Local playlist with service tracks.

**Event** The user opens a local playlist containing Yandex tracks.

**Response** The player requests up to 24 unique IDs at a time. After a partial failure, reopening requests only missing IDs.

**Check** With 50 entries and 49 IDs, the expected batches are 24, 24 and 1. If the second batch fails, reopening retries only its 24 IDs. Opening the playlist again should send no requests.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/playlist.rs#L56) · [open](commands.md#open) · [Selections and playlists](playlists.md)

- Demo · [End loads the next page at the bottom of the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-pagination.gif)

### Y43

**Start My Wave**

`Enter · Play`

**Start** Service home.

**Event** The user presses Enter on the station.

**Response** The player requests the first track. The background moves and Play changes to Pause.

**Check** The user restarts the station after the session expires. The station itself cannot enter the queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#radio-queues) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/wave.rs#L153) · [activate](commands.md#activate) · [Playback and audio](playback.md) · [Route 13](routes.md#route-13)

- Demo · [A local track drives the station background and icon in a test build](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-station-light.gif)

### Y44

**Pause My Wave**

`Space`

**Start** My Wave.

**Event** The user presses Space during playback.

**Response** The icon changes smoothly. The background freezes on the current frame and resumes moving on playback.

**Check** Pressing Space again resumes playback.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#radio-queues) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/station.rs#L456) · [play-pause](commands.md#play-pause) · [Route 13](routes.md#route-13)

- Demo · [A local track drives the station background and icon in a test build](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-station-light.gif)

### Y45

**Advance to another track**

`]`

**Start** My Wave.

**Event** A song ends or the user skips it.

**Response** The player changes tracks. The service receives listening, skip and completion events.

**Check** Does the service receive only one final event per item?

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#radio-queues) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/wave.rs#L153) · [next](commands.md#next) · [Route 13](routes.md#route-13)

- Demo · [Playback advances to the next track and then another album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-change.gif)

### Y46

**Extend the queue**

**Start** My Wave.

**Event** My Wave reaches either of the last two tracks.

**Response** The player requests another batch of recommendations and appends it to the queue.

**Check** Pausing prevents new requests. A change to the end of the queue invalidates a pending response.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#radio-queues) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/radio.rs#L148) · [Queue](queue.md) · [Route 13](routes.md#route-13)

### Y47

**Retry recommendations**

**Start** My Wave queue extension.

**Event** A recommendation request fails temporarily.

**Response** The player retries up to three times after 2, 5 and 15 seconds, honoring longer server delays.

**Check** Automatic retries stop if the delay exceeds 300 seconds or authorization fails.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#radio-queues) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/radio.rs#L252) · [Route 13](routes.md#route-13)

### Y48

**Refresh an expired link**

`Enter`

**Start** Track playback.

**Event** The service returns 401, 403, 404 or 410 during stream URL lookup.

**Response** The plugin requests available stream options one more time.

**Check** The user restarts playback if no URL is available and waits after a 429 response.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/playback.rs#L217) · [activate](commands.md#activate)

### Y49

**Handle an expired session**

`Enter`

**Start** Service page.

**Event** The service requires a new sign-in on a personal page.

**Response** Sign in appears and public search still works. Enter may leave the personal list unchanged.

**Check** What does the personal page show after access returns and the user sends a fresh request?

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/tests.rs#L755) · [plugin](commands.md#plugin)

- Demo · [The Replay test service asks the listener to sign in](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/relay-signin.gif)

### Y50

**Handle an unavailable stream**

**Start** Full list.

**Event** The user starts a track and the stream URL request returns 403.

**Response** Only Stream unavailable appears. The service queue has no current track. Enter retries the request.

**Check** Switching to Local leaves playback stopped. With three saved tracks, `:resume-library` restores all three and the saved position.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/playback.rs#L5) · [activate](commands.md#activate)

- Demo · [The Replay test service reports an unavailable stream](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/relay-denied.gif)

### Y51

**Handle an oversized response**

**Start** Liked tracks.

**Event** The collection response exceeds 512 KiB.

**Response** The request may fail. Catalog search remains available separately.

**Check** Retrying leaves the response size unchanged. The user looks up individual tracks in the catalog.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [view](commands.md#view) · [Search and commands](search.md)

### Y52

**Handle rate limits**

**Start** Service page.

**Event** The service returns HTTP 429.

**Response** Search shows the wait time. The collection asks the user to retry later. Search never retries automatically. Try again refreshes the list.

**Check** With a four-second delay, search must show no automatic retry after 4.5 seconds. What happens on a manual retry with two rows?

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/src/lib.rs#L20)

- Demo · [A manual retry follows a simulated rate limit in Replay](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/relay-limit.gif)

### Y53

**Restore Home**

`⌘/Ctrl+W · Show window`

**Start** Yandex Music home.

**Event** The user closes the window on Home and reopens it from the Dock.

**Response** The player restores Home. The local Albums tab leaves the service selection intact.

**Check** Restoration depends on the previous session, source version and start tab. An explicit navigation command takes priority.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-window) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L2963) · [close-window](commands.md#close-window) · [show-window](commands.md#show-window) · [Window and focus](window.md) · [Route 14](routes.md#route-14)

- Demo · [The Orbit demo service returns to Home when the window reopens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-reopen.gif)
