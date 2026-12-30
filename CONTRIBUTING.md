# Helping with Quoll

Thank you for looking. Bug reports, ideas and code are all welcome.

## Reporting a problem

Open an issue. Say what you did, what happened and what you expected, with your Windows
version and the site if there is one. Leave out anything private, such as your history.

**Security problems:** please do not open a public issue. Use "Report a vulnerability"
on the repository's Security tab, so it can be fixed first.

## Sending a change

1. For something big, open an issue first, so nobody does work that cannot be used.
2. Fork the repository and make a branch. Nobody pushes to `main` directly.
3. Before you open a pull request, run:

       cargo fmt
       cargo clippy --all-targets -- -D warnings
       cargo test

4. Open the pull request. Say what it changes, and what you did and did not test. The
   same three checks run on it, and the owner looks at it before it is merged.

One change per pull request, please. The README says how to build Quoll, and
`docs/how-it-works.md` explains how the code works and why some of it looks odd.
AI tools are fine, if you understand and have checked the result.

## Rules that keep Quoll safe

- SmartScreen stays on.
- Web pages can never send commands to the toolbar, and the toolbar never loads a website.
- Text from websites, such as titles, is only ever shown as text.
- Quoll never stores passwords, and only fills one in after a click.
- Do not add the ad blocking lists to the repository. They have their own licences.
- Do not copy code from KeePassXC or other GPL projects. Quoll uses the MIT licence.
- After adding or updating a library, run `python tools/licences.py`.

By sending a change, you agree that it is released under the MIT licence.
