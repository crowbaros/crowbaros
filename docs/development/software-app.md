# The Software app's design

[Tracker #1815](https://github.com/crowbaros/crowbaros/issues/1815) · [Design system](../../DESIGN.md) · [Craft guide](../design-craft.md)

**Software** replaces Packages. It opens on apps, installs them ready to use
and updates the whole machine with one click. Jim Martin approved these
screens on 2026-12-24 for [#1820](https://github.com/crowbaros/crowbaros/issues/1820),
and [#1821](https://github.com/crowbaros/crowbaros/issues/1821) builds them.

The pictures are mockups, not captures of the app. App names, icons and most
current versions and download sizes are real. Earlier versions, the list of
updates, disk sizes and dates are examples. An app's place here is
no record that it works on CrowbarOS. The mockups use the tokens and components
in `DESIGN.md` and need no change to it.

## The frame

- A 176px sidebar holds **Discover**, **Installed** and **Updates**, with
  **System packages** at the bottom. Updates shows how many are waiting.
- One search field stays in the same place on every page. Ctrl+L focuses it.
- Each page has one filled accent button at most, besides the selected page
  in the sidebar.
- A running install shows its progress in the sidebar, so the person can keep
  browsing.
- Below 704px the sidebar becomes a row with the page name and a chevron.
- Raw command output sits behind **Details**.

## Finding an app

### Discover

The whole catalog by group. A row of tabs narrows it to one group or to web apps. **Install** and **Open** work from the list, and a name opens the app's page. There is no featured or popular row.

![Discover in Dark](assets/software-mockups-2026-12-24/discover-dark.webp)

[Light](assets/software-mockups-2026-12-24/discover-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/discover-narrow.webp)

### Web apps

A web app is marked wherever it appears. **Add a website** is here and on an empty search.

![Web apps in Dark](assets/software-mockups-2026-12-24/web-apps-dark.webp)

[Light](assets/software-mockups-2026-12-24/web-apps-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/web-apps-narrow.webp)

### Add a website

The address fills in the name and icon, and the person can change both.

![Add a website in Dark](assets/software-mockups-2026-12-24/add-website-dark.webp)

[Light](assets/software-mockups-2026-12-24/add-website-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/add-website-narrow.webp)

### Search

Catalog apps come first. Void's other packages sit apart, under their own names and descriptions, and say that CrowbarOS has not tested them. Void's `notion` is a window manager, so it must never pass for the notes app.

![Search in Dark](assets/software-mockups-2026-12-24/search-dark.webp)

[Light](assets/software-mockups-2026-12-24/search-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/search-narrow.webp)

### Search with no match

The empty result offers the Agent first, then adding a website.

![Search with no match in Dark](assets/software-mockups-2026-12-24/no-match-dark.webp)

[Light](assets/software-mockups-2026-12-24/no-match-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/no-match-narrow.webp)

### Found by the Agent

The page says who found the app, that CrowbarOS has not tested it, where it comes from and how the download is checked. The person chooses **Install** or **Discard**.

![Found by the Agent in Dark](assets/software-mockups-2026-12-24/found-by-agent-dark.webp)

[Light](assets/software-mockups-2026-12-24/found-by-agent-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/found-by-agent-narrow.webp)

### Offline

The catalog can still be browsed. Installs and updates wait for the network.

![Offline in Dark](assets/software-mockups-2026-12-24/offline-dark.webp)

[Light](assets/software-mockups-2026-12-24/offline-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/offline-narrow.webp)

## Installing and removing

### An app's page

One main button, then the facts: where it comes from, version, download size, what else it adds and what needs a yes. The page asks nothing itself. Fulcrum draws the ask.

![An app's page in Dark](assets/software-mockups-2026-12-24/app-page-dark.webp)

[Light](assets/software-mockups-2026-12-24/app-page-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/app-page-narrow.webp)

### Installing

Progress takes the button's place.

![Installing in Dark](assets/software-mockups-2026-12-24/installing-dark.webp)

[Light](assets/software-mockups-2026-12-24/installing-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/installing-narrow.webp)

### After an install

Setup that needs root is already done. The one step left becomes the main button.

![After an install in Dark](assets/software-mockups-2026-12-24/after-install-dark.webp)

[Light](assets/software-mockups-2026-12-24/after-install-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/after-install-narrow.webp)

### Installed

Only the apps the person added. Libraries and the apps that come with CrowbarOS stay out.

![Installed in Dark](assets/software-mockups-2026-12-24/installed-dark.webp)

[Light](assets/software-mockups-2026-12-24/installed-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/installed-narrow.webp)

### Removing an app

Settings and data stay unless the person ticks the box, which moves them to the Trash. The question names what is in them and how large they are.

![Removing an app in Dark](assets/software-mockups-2026-12-24/remove-dark.webp)

[Light](assets/software-mockups-2026-12-24/remove-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/remove-narrow.webp)

## Updating

### Updates

One button. Apps come first, then the kernel, the graphics driver and one line for every other system package. A line below says that a snapshot is taken first.

![Updates in Dark](assets/software-mockups-2026-12-24/updates-dark.webp)

[Light](assets/software-mockups-2026-12-24/updates-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/updates-narrow.webp)

### While updating

Five steps in plain words: snapshot, download, system, apps and clean-up. Closing the window does not stop it.

![While updating in Dark](assets/software-mockups-2026-12-24/updating-dark.webp)

[Light](assets/software-mockups-2026-12-24/updating-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/updating-narrow.webp)

### The result

What needs the person comes first: a restart, then anything that failed or has to be reopened. The restart is offered here once, with no later reminder.

![The result in Dark](assets/software-mockups-2026-12-24/update-result-dark.webp)

[Light](assets/software-mockups-2026-12-24/update-result-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/update-result-narrow.webp)

### When no snapshot can be taken

Nothing changes. The page gives the reason and offers **Try again** and **Update without a snapshot**.

![When no snapshot can be taken in Dark](assets/software-mockups-2026-12-24/update-stopped-dark.webp)

[Light](assets/software-mockups-2026-12-24/update-stopped-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/update-stopped-narrow.webp)

### Up to date

The last 3 update snapshots are listed with **Go back**. Studio Settings keeps the full list under Storage.

![Up to date in Dark](assets/software-mockups-2026-12-24/up-to-date-dark.webp)

[Light](assets/software-mockups-2026-12-24/up-to-date-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/up-to-date-narrow.webp)

## System packages

### System packages

Every installed package, and everything Void has. Each row says why the package is there: part of CrowbarOS, needed by others or added by the person. Only a package the person added has **Remove**.

![System packages in Dark](assets/software-mockups-2026-12-24/system-packages-dark.webp)

[Light](assets/software-mockups-2026-12-24/system-packages-light.webp) · [Narrow window](assets/software-mockups-2026-12-24/system-packages-narrow.webp)
