# Security policy

## Reporting a vulnerability

Please report problems privately. Do not open a public issue.

Use GitHub's private vulnerability reporting: open the [Security tab](https://github.com/egesecgin/wrat/security) of this repository and choose "Report a vulnerability". Say what you found, how to reproduce it, and what you think it allows. Only the maintainer sees the report.

You will get an answer as soon as I can give one. This is a spare-time project, so please be patient. Once a fix is released I am happy to credit you, if you want that.

## What is in scope

- The updater: how it finds, downloads and installs a new version.
- Downloads and checksums, including model downloads and the install script.
- How API keys for cloud engines are stored, sent and logged.
- The clipboard and paste: leaking what was dictated, or pasting into the wrong place.
- The background service and its global shortcuts.

Out of scope: problems that need an attacker who already controls your Mac or your account, and bugs in the engines or models themselves. Report those to their own projects.

## Supported versions

Only the latest release gets fixes. Please check that the problem is still there in the newest version before you report it.
