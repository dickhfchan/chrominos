# ADR-0053: Help center, What's new, Report an issue

* Status: accepted
* Date: 2026-12-12

## Context
Chrome's ⋮ › Help has:
* Help center: Google's online support site, in a new tab.
* What's new: `chrome://whats-new`, highlights of the release.
* Report an issue… (⌥⇧I): `chrome://feedback`. You describe the issue;
  the page's URL and system information are optional; Send posts the
  report to Google.

Chrominos has no support site and no feedback service.

## Decision
* **Help center** opens `chrominos://help`, built into the browser so
  it works offline. It lists what Chrominos does today and the keyboard
  shortcuts, linking to the browser's other pages.
* **What's new** opens `chrominos://whats-new`: cards for the latest
  features and the version (from `settings.get`).
* **Report an issue…** (menu or ⌥⇧I) opens `chrominos://feedback`,
  laid out as Chrome's form:
  * "Describe the issue in detail";
  * URL (optional), filled with the tab's URL unless it is a
    `chrominos://` page;
  * "Include the Chrominos version and system" (checked);
  * Cancel and Send. Send is disabled until there is a description.

  Send opens a new issue on the project's GitHub with the report as its
  title and body, so the user reviews it there before anything is sent.
  Nothing leaves the browser until then.
* Each opens like the other browser pages (`show_singleton`): in the
  tab already showing it, else a new tab.

## Consequences
* Reports go through GitHub, not a service of our own, so the reporter
  needs a GitHub account (and access to the repository).
* Chrome's feedback options not yet done: the screenshot, attaching a
  file, and the email address.
* What's new is written by hand with each release.
