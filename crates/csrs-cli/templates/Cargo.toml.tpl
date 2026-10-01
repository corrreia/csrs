# A csrs plugin. Only [package] (with [package.metadata.csrs]) and
# [dependencies] are used; csrs and serde are provided.
[package]
version = "0.1.0"
authors = []
description = "{{title}}: says hello"

# What the plugin may do beyond the basics, and the plugins it works with.
# `csrs check` tells you which capabilities your code looks like it needs.
[package.metadata.csrs]
capabilities = []

[package.metadata.csrs.dependencies]
# econ = "1"                                 # needs the econ plugin
# match = { version = "1", optional = true }  # works with it if installed

[dependencies]
