# An idle visit

Fulcrum connects to the launcher's private Unix stream socket only while the
desktop may show idle art. The launcher checks the compositor's user ID on the
connection. [The invitation](invite) is the single ASCII byte `1` and exactly
one `SCM_RIGHTS` descriptor, the client end of a new Wayland stream. There is
no reply. Neither end writes another byte. Closing the invitation withdraws
permission, including while the player starts. A new visit needs both new
streams. No path, command, key or account name crosses this channel.
