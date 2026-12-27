# Software

Software (`crowbaros-software`, application ID `com.crowbaros.Software`) finds,
installs, opens, updates and removes apps. The catalog comes first. Every Void
package is there too, on a page of its own and in the search. The window runs as
the person, never as root, and starts no terminal.

| Page | What it shows |
| --- | --- |
| **Discover** | The catalog, by group. **Install** and **Open** work from the list. **Web apps** has the websites the person added, those of the catalog, and **Add a website** |
| **Installed** | The apps the person added, with their version and size. The apps that come with CrowbarOS are not listed |
| **Updates** | [What has an update](#updates), and the way back |
| **System packages** | The installed packages with why each is there, and all of Void's |

A name leads to the app's page: what it is, where it comes from, its version and
size, what else it adds and what it needs. It has one primary action, **Install**,
**Finish setup**, a step that is the person's own such as **Sign in**, **Update** or
**Open**. The page of a person's own recipe says that CrowbarOS has
not tested it, names where its download is and not the maker it claims, and holds
the recipe's text under **Recipe**. **Discard recipe** moves the file and its icon
to the Trash while the app is not installed.

An app whose files only root can change is installed only while they are there. When
their folder in `/opt` is gone, as after a snapshot is restored, the app stays on
**Installed** and says **Its files are missing**. Its page offers **Install** and
**Remove…**, or **Remove…** alone when it has no recipe that can be used.

A web app has **Web app** beside its name. Its page says which website it is, and
in which browser it opens now. It has no version, size or update. A website that
CrowbarOS does not ship is always shown with its own address, whatever its recipe
says of it. One with no icon that can be drawn has the symbol of a website. An
installed app is a web app or not by how it was installed. When its recipe is now
for the other, the page says so, and the app is removed as what it is.

An app from Void's packages that CrowbarOS ships a recipe for stands for its packages
once it is installed, and before that for its own package alone, so no list shows it
twice. Each link, row and removal of such a package is the app's. **Install** adds the
packages and does the setup, behind one yes. The question before its removal names the
packages and services that go, and what stays on the machine. It updates with the system,
on **Updates**. While part of its setup is not done, or no longer holds, its page says
which part and has **Finish setup**, which does what is left. **Installed** marks it too.
After an install that failed on the way, every other page has **Finish setup** as well.
It is the button of the app's own page, and waits for the network where that one does.
The question before a removal also names those of the app's packages that stay.

A question before a removal is about one thing. When that becomes part of another app
or goes while the question is open, the question is left, with the reason, and nothing
is removed. When the installed packages change while it is about an app from Void's
packages, what goes and what stays is read again, and **Remove** waits for that.

While the system waits to go back to a snapshot, every page but Updates says "Your system goes back
to a snapshot at the next restart. Restart first." with **See updates**, which leads to
the restart. It is then the only **See updates** on the page. Until then **Install**, **Finish setup**, **Update** and **Remove** wait
where they would change the system: for every Void package and app from Void's packages,
for an app that needs a Void package that is missing, and for one with files that only
root can change or with a recipe that runs commands as root. **Try again** beside an app
in an update's result waits by the same rule. A web app, and an app that is in the home
alone, can still be added and removed, since the restart leaves the home as it is.
Software looks whether a restore waits when it opens, each time its window is in front
again, once a job has ended and when the person goes back to a snapshot on **Updates**.
When no answer comes, as while the root helper starts again, it keeps to the last one.
When the root helper answers that it cannot read where snapshots are kept, it refuses
nothing, so Software no longer waits either.

An install can leave a step to the person, such as signing in to Tailscale. The app's
page has it as its primary action, and any other page leads there once the install is
done. It opens the page the step goes on at in the person's browser. Software asks the
app whether the step is done before it offers it, and each time its window is in front
again. One question is under way for an app at a time. What the app said ends with that
install of it: once the app is removed, or a job installs it anew, it is asked anew, and
an answer that comes late changes nothing. A step that is done is offered nowhere. What
the page said of a step goes once the step, or the rest of the setup, is another.

**Add a website** makes an app of any `https` address. Typing contacts nobody. Enter,
**Look up**, or going on to the name looks the address up, and the form then shows the
name and the icon the site gives itself. Both can be changed: a name the person typed
is never replaced, and **Choose another** takes a PNG or SVG of theirs. An SVG that
takes more than 20 seconds or 1 GiB of memory to draw is refused.

What the form shows is what is added. With no icon in the form, the app has the
browser's symbol, and nobody asks the site again. **Add** waits while an icon is on its
way: until the site is read, or the chosen file is drawn. **Stop** or **Leave it out**
goes on without it. Leaving the page ends a drawing too, and it begins again when the
person is back.

The host always stands between the address and the name, as a browser writes it, so
that no name and no letter from another alphabet can pass for another website. A
look-up can take most of a minute. **Stop**, a new address or leaving the page ends it,
and a site that was not read can be added all the same, with a name made from its
address. When an app has the website already, the form names it and leads to it. What is
wrong with an address or a file is said under it, and what was typed stays.

Nothing is written until **Add**, which begins a job: the website's page takes the place
of the form and becomes the app's page once that is there. When it was not added, the
form is back as it was, with the reason. The form keeps what is in it until **Cancel**
or until the website is added.

The search field looks through the catalog, the installed apps, every Void package
and every installed one, so that a package Void no longer has, or whose list
cannot be read, is found too. Apps come first. The packages follow under their own
heading, since nobody at CrowbarOS tested them. An app is found by what Void says
of its package too. Until the installed packages are read, no package is offered
for install.

When a package repository does not answer, Software keeps the packages from
the others. The search, **All of Void** and a package's page say that some
packages or versions may be missing. The lists offer **Try again**, even
when nothing matched.

A Void package with a launcher entry is found by the names of the apps in it,
and shown by the name and icon of the one it is known by, from [the file Base
ships](../../docs/development/void-apps.md#in-base). That holds for an installed
package that Void's index does not name too, and while the index cannot be read.
An app can be a small part of its package: the only one of `nvidia`, the
graphics driver, is "NVIDIA X Server Settings". So the package's own name always
stands beside the app's, the line below is Void's own and says what the package
is, and whatever installs or removes it names the package. When there is little
room the app's name is cut before the package's.

In the search a row names up to three of the other apps in the package, those
that match what was typed first. Its page lists them all with their icons. Once
the package is installed, the page has **Open** for the app it is known by, also
when the package is part of CrowbarOS or was added for another, and one for each
of the others. Only a launcher entry that the package itself brought is opened.
One that the person hid has no **Open**, and the package keeps its name and
icon. A collection such as `puzzles`, which is named for none of its apps, keeps
its own name and the symbol of a package, and its apps are opened from that list
alone.

The package of the very name typed comes first, then one with an app of that
very name. Among packages that match equally well, those with an app come before
the rest.

A package that an app of the catalog stands for is only found as that app, under
the catalog's name and icon. An app that comes from its maker stands for a
package too when both the package and the app it is known by have its names, as
for Ghostty. Once that package is installed, it has its own row, since **Open**
and **Remove…** are then about it. While the maker's app is not installed, the
package's row stands in place of the app's in every list. That stays so while the
installed packages are read again, and when that fails. A package that shares
only one name with an app of the catalog, as `notion`, a window manager, does,
is another program and always has its own row. A recipe of the person's own stands for
no package and no app of the catalog, whatever its name: its row says **Your recipe**,
and the package keeps its own.

The list of all of Void's packages keeps the row of such a package, as `ghostty`.
**Install** there, and the page it leads to, are about the package of Void's and
never about the maker's app. For an app that is made of Void's packages, both are
the app's.

A search that finds nothing offers **Ask the Agent to find it**, and beside it **Add it
as a website** when an address was typed, which opens the form with it. The first opens the
Agent's surface on a new thread that names the app and asks for a recipe, never
for an install. When Lever is offline or needs setup, the words wait there as a
draft and Software says why. When the surface waits for an answer of the
person's, nothing is asked, and it says that. Without a network the button waits.
Software is not told how the thread ends. Once the Agent was asked it says that
alone, remembers it while the window is open, and offers **Ask again**.
What the Agent saves shows in the search at once, and the Agent opens its page.
There the person sees where it comes from and what checks the download, and
chooses **Install** or **Discard recipe**. **Open the thread** leads back to the
Agent's work.

A recipe names the thread that saved it, and the page says "The Agent found this
for you" only then. A file that names none may have been written by anybody, so
its page claims no author. The mark is no proof either: any program of the
person's can write the file. What an install rests on is the origin and the
checksum, which are the engine's to read and to hold the download to. So the page
names each place whole, with the commands the recipe runs. **Install** waits
until that is read and the release is looked up, since a release can name a file
elsewhere. A list has **Look over** in place of **Install** for such an app. Once
it is installed, the page names where its files came from. When its
recipe has changed since, a panel shows what the recipe would do now and has
**Install again**, and until then no update uses it. A removal goes by what was
noted at the install.

An install, an update or a removal is a [job](../../GLOSSARY.md) that goes on when
the window is closed. Its progress takes the place of the button on the app's page
and in its row, and stands in the sidebar, or in the bar of a narrow window. An
update of everything stands there too. **Cancel** is there while the job can still
be called off. One runs at a time: until it ends, the other buttons that would
start one are disabled. A failure is said on the app's page, or above any other
page until it is dismissed, which works while another job runs too. So is what
another app lacks once a removal took a package with it, and an app that still
runs once it was updated or removed. After a restart none of this is said any more,
only that a job was cut short. The page of an app with an update says when it is
running now.

A failure says in plain words what happened and what to do: that the disk is full,
a download failed, another package would break, Void's list cannot be read,
another program is changing the packages, or the system has to be updated first.
The last is so when an install needs newer packages than the system has. Void's
packages are updated together, never one alone, so such an install [stops before
the ask](../../libs/crowbar-actions/README.md#an-install-only-adds), and **See
updates** leads to Updates, which looks again. When an installed package is in the
way, the failure names it as the one to remove first. When only an old version of it
is, the update comes first, and it is to be removed only if no update waits.
**Details** on the app's page holds what the job printed, and the line on the
other pages leads there.

**Remove…** asks first. The question names the folders the app keeps, with their
sizes, and offers to move them to the Trash. The offer is not ticked. It says
which folders stay because another app uses them, where the person's own work is,
and which packages go too. For a web app there is no offer: its window and
launcher entry go, with the person's own recipe if it has one, and the browser
keeps the site's data and sign-in. When it is not known whether another app uses
the folders, or the Trash cannot be used, there is no offer and the question says
why. While the offer is ticked and a program uses the app's folders, the question
says to close the app first, or names the other program that does, and **Remove**
waits until it is closed. From the yes until the job for it is there, nothing
starts the app from its page or its row. When it is not known what else needs the
app's packages, it says that they stay. For a Void package the question names the
package and not its app, "Remove nvidia?", and says which apps go with it. A
package that CrowbarOS or another package needs has no **Remove…**, and says why.
Removing a package takes that one alone. What only it needed stays until an update
of everything cleans it up.

Without a network the pages still open. **Install**, **Update**, **Update
everything** and **Check again** wait.

## Links

`crowbar-packages://` and a page's name open that page: `discover`, `installed`,
`updates` or `system`. `website` opens the form that adds one. It takes no address,
and leaves alone what the person typed in the form before. The others are `app/<name>`, `app/<name>/remove`,
`package/<name>` and `entry/<launcher entry ID>/remove`. The last opens the
question about the app or package that brought the entry. When that cannot be
looked up, Software says so and offers **Try again**.
`crowbar_actions::software::links` writes and reads them. A link only shows a
page. None installs or removes anything.

There is one window. A second start hands its link to the window that is open,
over a [private socket](../../libs/crowbar-ui/README.md#settings-navigation), and
brings it to the front.

## Keyboard

| Keys | What they do |
| --- | --- |
| Ctrl+L | Search |
| Ctrl+1 to Ctrl+4 | The pages, in the order of the sidebar |
| Alt+Left | Back, to the row that led here |
| Escape | Leaves the search, the remove question, the page list or the form for a website. While an address is looked up, stops that first |
| Enter | In the address of a website, looks it up. In its name, adds it |
| Tab | Stops once in the sidebar and once in a row of tabs |
| Up, Down, Home, End | Move through the sidebar. Up and Down also move through System packages |
| Left, Right, Home, End | Turn the tabs |
| Shift+Page Up, Shift+Page Down | Scroll the page and leave the focus where it is |
| Ctrl+Q | Closes the window |

After **Install**, the focus stays in the same place: on **Cancel**, then on
**Open**, **Sign in** or **Finish setup**. An app with nothing to do next leaves it
on its name. **Update everything** hands it to **Cancel** in the same way, and so
does a removal that is confirmed on the item's own page. After a removal it goes to
the next row of the list, or stays beside the app's name on its page.

When a control goes and nothing takes its place, the focus moves to the name of the
page, to the bar of a narrow window, or to **Browse apps** once nothing is
installed. The page of an app or a package opened with a key begins on its name.
The other pages do so too, or on the bar in a narrow window, unless the focus is on
something that stays, such as the sidebar or the search field. Updates begins on its
first button. From the name, Tab goes on to the page's first control, and the arrows
scroll.

The later clicks of a double click count only where the first changed nothing, so
they never press a button that came up under the pointer.

In a window less than 704px wide or 440px high, a bar with the page's name takes
the place of the sidebar and opens the page list. Larger text needs more room, so
the sidebar gives way sooner.

## Updates

**Updates** lists the apps and Void packages that have an update, with one
button, **Update everything**. The page opens on what the last look found and
looks again when that is older than 10 minutes or from before the machine
started, or when the person chooses **Check again**. Nothing is installed by a
look. An app leads to its page. The Linux kernel and the NVIDIA driver, which
need a restart, have a row each. The other packages share one, and **Show**
lists them. An app is named as in the catalog, while the ask names its recipe's
file.

An app that no update takes has a line of its own above the updates, with why and
**Look over**, which leads to its page. Its recipe changed, its files come from
another place now, or its recipe is gone or cannot be used. It is not counted
as an update. The line stays until a look finds that an update takes the app
again, or the app is installed again or removed. Until then the page says at most
that everything else is up to date.

An app whose files only root can change, such as 1Password, has a line there too,
with why and an **Update** of its own, which asks for those files. **Update
everything** leaves it out, and its result has the same line and counts no failure.
It is an update that waits, so the icon in the bar stays until it is updated.

The button calls `crowbar_actions::software::updates::start_in_background`,
the same [action](../../libs/crowbar-actions/README.md#updating-everything) the
Agent uses. There is one ask, however much the update holds, and none when only
vendor apps are updated and need no Void package. The page then promises no
snapshot, since none holds the home. Before the yes the
page offers **Cancel**. After it, the page shows each step in plain words, with
the raw output behind **Details**. The update runs in a process of its own, so
closing the window never stops it. While one runs, and until the person has left
its result, Software opens on this page. Closing the window while it shows the
result counts as leaving it. A result that came while no window showed it is
there at the next opening. It gives way to the list once a later look has found
updates, unless something in it still needs the person: a part that failed, an
app to reopen, or a restart. An app that no update takes has its line in the list
too, so it keeps no result there.

The result puts first what needs the person:

- **Restart now** or **Later**, when a new kernel, graphics driver or C library
  needs a restart. It is offered here alone, and not again after a restart or
  once the person leaves the result, even while an app from it is tried again.
  When nobody answered it and the next update is called off, the offer stands
  above the list. When that update fails, stops partway or can make no snapshot,
  the offer is below what the page says of it.
- Each app, or the system's packages, that was not updated or could not be
  checked, with **Try again**, or with **Look over** for an app that no update
  takes. An app tried again leaves the list once it is updated, and the rest of
  the result stays.
- Each app that is updated alone, with its **Update**.
- Each app that still runs its old version.
- What was cleaned up, and how much space it held. What could not be removed is
  under **Details**, with the names of what went.
- **Go back…**, which has the system return to the snapshot at the next restart.

When no snapshot can be made, nothing is updated. The page says why and offers
**Update without a snapshot** and **Try again**. An update that was cut short
says so, with the way back when its snapshot was made. One cut short while it
cleaned up says that the updating was done. While the system waits
to go back to a snapshot, the page offers that restart in place of an update. The snapshots of the last
3 updates are listed below the updates. The link `crowbar-packages://updates` opens this page. The
[updates icon in the bar](../shell/README.md#how-it-behaves-on-the-desktop) and the Command Launcher's **Updates** open it.

## How it is built

`crowbaros_software`, the library, has no window in it. `model` holds what was
read and turns it into what a page shows: words, facts and buttons. `calls` is
the one way to the machine, behind the trait `Machine`. The program's `ui` draws
the model. A page is a function that answers with an `Act`, and `ui/mod.rs`
carries it out.

`sample`, behind the feature of that name, is a made-up machine with the apps and
sizes of the design. The tests run on it. `--features gallery` adds
`--gallery <scene>`, which draws one state of a page with no real machine behind
it, with `--light` and `--text <px>` for the look.

## Build and run on Void

From this directory with Base's GPUI build dependencies installed:

```sh
python3 ../../third_party/gpui/packaging/prepare-gpui.py
cargo build --release --locked
cargo test --locked
../../target/release/crowbaros-software --version
../../target/release/crowbaros-software
```

Run the last command in the person's Wayland session. Base installs the binary
and the desktop entry.
