Proton Demo is metadata-only: there is no real Game.exe here. It shows how a
Windows build that runs through Proton is described in plume.toml. The server
will list and serve it, and `plume install proton-demo` will download these two
files, but `plume play` will fail because Game.exe does not exist. Copy this
plume.toml next to a real Windows build to use it as a template.
