Test-only certificates for `tests/gateway.rs`: a throwaway CA (its key was
deleted after signing) and a `localhost` server certificate signed by it.
They protect nothing and must never be used outside these tests.
