# Base's launcher is the one way the shell and Lever Settings reach the person's settings

**Status:** accepted on December 8, 2026, by Jim Martin.

The shell runs as an account of its own and cannot read or write the person's home. On Base it asks Base's launcher service, which runs as the person, to save a screenshot, read the saved appearance and the wallpaper, keep the dock's pins, and keep where the Agent's surface shows. Two things had grown beside that:

- **The shell could do each of those itself.** Eight branches in the shell did the work in its own account when no launcher socket was named, for running the shell outside Base. On Base none of them ran, yet each was a second path through the same act, and one of them kept where the Agent's surface shows in a file of the shell's own.
- **`drawer.json` had two writers.** The launcher wrote it for the shell, as `{"fraction":null,"popped":false}`, opening the person's settings folder without following a link. Lever Settings wrote it too, as `{"popped":false}`, to a path it worked out from `$HOME` on its own.

## The decision

- **Base's launcher is the one writer of where the Agent's surface shows.** Lever Settings asks it to save, on the launcher's socket for the person's apps, and writes no file. The launcher serves that request with the function that serves the shell's, so the file has one form and one rule for where it may be written.
- **The launcher's socket for the person's apps takes that one more request.** It still starts an app, and now also saves where the Agent's surface shows. It is the person's own setting, and only the person's account may ask. Every other request of the shell's is still refused there.
- **The shell does nothing with the person's files without the launcher.** The eight branches are gone. Started with no launcher socket, the shell runs, and each of those acts reports that there is no launcher service, as it does when the launcher cannot be reached.
- **Lever Settings still reads `drawer.json` itself.** The launcher's socket for the person's apps offers no read, and none is added here.

## Considered Options

- **One writer function in a library, called by both processes.** Rejected: the bytes would agree, but two processes would still write one file, each with its own idea of the folder and of what a link there means.
- **Keep the shell's own branches for work outside Base.** Rejected: a path that Base never takes is checked by no one, and the one that kept the surface's place was a second owner of a setting.
- **Give the person's apps a read as well.** Not taken here: nothing needs it yet, and each request on that socket is one more thing any program of the person's can ask.

## Consequences

- Lever Settings cannot save where the Agent's surface shows when the launcher is not running; it says so. A save is a request and a reply, which can wait behind a launch for some seconds.
- Any program running as the person can ask the launcher to save where the Agent's surface shows, as any such program could already write the file.
- A file Lever Settings wrote before, with no `fraction`, is still read by every reader as it was.
- The shell started outside Base shows the built-in appearance and wallpaper, keeps the dock's pins and the surface's place only while it runs, and saves no screenshot.
