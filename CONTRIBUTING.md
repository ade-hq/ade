# Contributing

For Linux prerequisites and build commands, see [README.md](README.md#build-on-linux). Run `npm run check` for source checks. Unit tests, end-to-end tests, and the full `npm run gate` run in CI on GitHub-hosted runners. CI on a pull request from a fork starts after a maintainer approves it.

Every commit here is public, so commits carry your GitHub noreply e-mail address (`<id>+<login>@users.noreply.github.com`, in GitHub's e-mail settings); the gate fails on any other address. `git config core.hooksPath .githooks` makes a push run the same check first.

Fork the repository, make your changes, and open a pull request. You may keep your fork public for that purpose; see [additional permissions](ADDITIONAL-PERMISSIONS.md).

Before we can accept a contribution, agree to the [contributor licence agreement](docs/cla.md) through the hosted [CLA assistant](https://cla-assistant.io/). It will comment on your pull request and let you sign there. The hosted app is planned for installation at release; it is not run through GitHub Actions.
