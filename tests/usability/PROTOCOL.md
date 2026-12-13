# Usability rounds (Phase 6)

Two rounds of five people each. Fix what round 1 finds before round 2.
Gate: mean System Usability Scale (SUS) score above 68 in round 2, and no
task that more than one person in a round could not finish.

## People

Five per round, none of them developers. Aim for a spread: at least one
person over 50, one who mostly uses a phone, one who speaks isiZulu or
Tshivenda at home (to check the translations), and one with low vision or
who uses the keyboard only.

## Session (45 minutes, one person at a time)

1. Explain: "We are testing Protea, not you. Think aloud." Get consent to
   take notes (no recording without written consent).
2. Give the tasks below one at a time, on a card. Do not help unless the
   person is stuck for 3 minutes; note where they got stuck.
3. After the tasks, the person fills in the ten SUS statements
   (`protea_core::usability::STATEMENTS`, 1 = strongly disagree,
   5 = strongly agree).

## Tasks

| # | Task | Done when |
|---|---|---|
| 1 | Sign in with the PIN on the card | Desktop is showing |
| 2 | Switch to Gaming mode, then back to Desktop | Mode chip shows Desktop |
| 3 | Connect to the Wi-Fi network on the card | Tray shows connected |
| 4 | Play the song "Pata Pata" | It is playing |
| 5 | Make a playlist of two songs | Playlist shows both |
| 6 | Find the file "budget-2026" and open it | File is open |
| 7 | Delete a file, then get it back from the Trash | File is back |
| 8 | Turn the volume down to about a quarter | Volume near 25% |
| 9 | Change the PIN | New PIN works at sign-in |
| 10 | Use only the keyboard: open Settings and close it | Done without the mouse |

## Recording results

One line per person in `round-1.txt` / `round-2.txt`: the ten answers in
order, separated by spaces. Notes on where people got stuck go in
`round-N-notes.md`. Score with `protea_core::usability::summarise`.
