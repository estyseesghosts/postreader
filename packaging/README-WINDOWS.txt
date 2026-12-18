mbox-desktop 0.0.2 — portable Windows x64
=========================================

This archive was produced by the release workflow.

Run mbox-desktop.exe. It is a GUI application; no console window opens.

You can pass an archive on the command line:

    mbox-desktop.exe "C:\Mail\archive.mbox"

or double-click the executable and choose Open in the Action menu at the right
end of the toolbar, or drag an .mbox file onto the window. Recent archives are
kept in that menu, which also holds export, marks, Appearance (Aqua or Geist,
light or dark), Preferences and Help. There is no separate menu bar.

Requirements
------------

* 64-bit Windows 10 or 11.
* A DirectX 11 capable graphics adapter and DirectComposition, which the
  Silvestris/GPUI window layer requires.
* No installer, administrator rights, network connection, terminal, script
  runtime or mail client is needed.

What it does with your files
----------------------------

mbox-desktop reads an existing MBOX archive in place. It never writes to,
renames, moves or deletes the archive. The first open creates a per-user disk
index under:

    %LOCALAPPDATA%\mbox-desktop\index

Settings, bookmarks and recent files live under:

    %APPDATA%\mbox-desktop\settings.json

Exports and extracted attachments go only where you choose. There are no
accounts, no network features, no import and no synchronization.

Removing the program
--------------------

Delete this folder. To remove the caches and preferences as well, delete the
two folders above. No registry entries are created by this portable build.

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
