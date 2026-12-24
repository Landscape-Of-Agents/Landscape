Test-only TLS material for tests/network.rs (the broker reached from a second machine).
ca.pem is a throwaway CA whose private key was deleted after signing broker.pem (localhost,
127.0.0.1). broker.key protects nothing: never trust ca.pem or use these files outside tests.
