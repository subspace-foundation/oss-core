# Matchmaking vectors

`messages.json` and `errors.json` are the conformance vectors of the
`matchmaking` page (0.2.0, draft), copied unchanged from
`conformance/vectors/matchmaking/` of
[subspace-foundation/subspace-extensions](https://github.com/subspace-foundation/subspace-extensions)
at commit `1e4a80ef5aac254272a04f401218fb96aa8df791`. That repository is
MIT-licensed, like this one. The files are vendored rather than fetched, so
the tests run offline and always check the same cases.

`tests/matchmaking_vectors.rs` runs every case against
`oss_proto::ext::matchmaking` and checks the case counts, so a partial copy
fails. To update them, copy the files again from a newer commit and change
the commit above and the counts in the test.
