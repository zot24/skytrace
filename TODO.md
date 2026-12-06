# TODO

## Pilots following each other

This needs user accounts and login first. Neither exists yet.

Once pilots can log in, give the app a social side.

- **Follow.** A pilot can follow other pilots, and see the pilots they follow on the map.
- **Share location.** A pilot can show their own aircraft's live position to the people who follow them. It is off by default. The pilot chooses who sees it (followers, mutual follows only, or nobody) and can turn it off at any time.
- **Profile.** Flight hours, number of flights, aircraft types flown, and home airport. Pilots type these in at first. Later the app could count flights from the history the backend already keeps, once the pilot's aircraft is linked to their profile.

### Open questions

- How does a pilot prove an aircraft is theirs before its position is shown under their name? Anyone can type in a registration.
- Some owners block their aircraft from public tracking through the FAA's LADD and PIA programmes. Linking a profile must not undo that.
- Where do accounts and profiles live? They need a user store with backups, not the single `Hub` Durable Object that holds live traffic.
