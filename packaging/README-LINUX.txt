mbox-desktop 0.0.2 — portable Linux x64
=======================================

This archive was produced by the release workflow.

Extract the archive, then run mbox-desktop from the extracted folder. It is a
GUI application.

You can pass an archive on the command line:

    mbox-desktop path/to/archive.mbox

or start the executable and choose Open in the Action menu at the right end of
the toolbar. Recent archives are kept in that menu, which also holds export,
marks, Appearance (Aqua or Geist, light or dark), Preferences and Help. There
is no separate menu bar.

If the executable bit was lost while unpacking, restore it:

    chmod +x mbox-desktop

Requirements
------------

* 64-bit Linux.
* X11 or Wayland.
* A GPU driver capable of running GPUI.
* No installer, administrator rights, network connection, terminal, script
  runtime or mail client is needed.

What it does with your files
---------------------------

mbox-desktop reads an existing MBOX archive in place. It never writes to,
renames, moves or deletes the archive. The first open creates a per-user disk
index under:

    ~/.cache/mbox-desktop/index

Settings, bookmarks and recent files live under:

    ~/.config/mbox-desktop/settings.json

Both follow the platform directories, so $XDG_CACHE_HOME and
$XDG_CONFIG_HOME are honoured when set.

Exports and extracted attachments go only where you choose. There are no
accounts, no network features, no import and no synchronization.

Removing the program
--------------------

Delete this folder. To remove the caches and preferences as well, delete the
two folders above. Nothing is installed outside this folder and those two
directories.

Large archives
--------------

Message previews and conversions are bounded; a truncated preview or
attachment list is labelled as such. Complete raw, EML, MBOX and Maildir
export copies each message by its checked byte range.

Licences and attribution
------------------------

See NOTICES.txt and the licenses folder. The MBOX parser, search grammar,
threading and exporters come from the MIT-licensed mboxShell project; the
window layer is Silvestris and the application runtime is GPUI.
