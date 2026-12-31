# Git workflow

- Start work branches from the latest `origin/dev` and merge them into `dev` through pull requests.
- Merge `dev` into `main` through a release pull request. GitHub Actions publishes the Windows installer when that pull request is merged.
- Use the corresponding Git workflow skills from [trancore/skills-repository](https://github.com/trancore/skills-repository).
