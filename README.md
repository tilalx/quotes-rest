<img src="public/logo.svg" alt="" width="64">

# Quotes-Rest API Documentation

This API provides access to a collection of inspirational quotes. Below you'll find the API reference and details about the API's authors.

## API Reference

The full OpenAPI specification is in [`public/openapi.json`](public/openapi.json) and served at `/openapi.json`.

| Endpoint | Returns |
|---|---|
| `GET /random` | Random quotes, 5 unless `count` says otherwise, at most 100 |
| `GET /quotes` | Search results in pages, with the total number of matches |
| `GET /authors` | All authors with their number of quotes |
| `GET /tags` | All tags with their number of quotes |

`/random` and `/quotes` accept these filters, which can be combined:

| Parameter | Matches |
|---|---|
| `q` | Quotes containing all of these words |
| `author` | Part of the author's name, or the slug. Commas mean "any of" |
| `tag` | A tag. Commas mean "any of", repeating the parameter means "all of" |
| `minLength`, `maxLength` | Length in characters |

`/quotes` also accepts `sort` (`author`, `length`, `dateadded`), `order` (`asc`, `desc`), `limit` (up to 100, default 20) and `offset`.

Examples:
- One random quote: `/random?count=1`
- Three random short quotes about love or wisdom: `/random?count=3&tag=love,wisdom&maxLength=80`
- Einstein on imagination, longest first: `/quotes?author=einstein&q=imagination&sort=length&order=desc`

## Running

```sh
docker compose up -d --build
```

The service then listens on port 7080. It needs no database or configuration: the quotes in `data/quotes.tsv` are compiled into the binary, so run the command again after changing them.

With plain `podman run`, add `--sysctl net.ipv4.ip_unprivileged_port_start=80`.

Run the tests with `cargo test`.

## Quote sources

6,823 of the quotes come from [English Historical Quotes](https://huggingface.co/datasets/m-ric/english_historical_quotes) by Aymeric Roucher, published under the MIT License.

## Authors

- [tilalx](https://www.github.com/tilalx)