| Module | dwarpal | kong | nginx | envoy | traefik | apisix |
|---|---:|---:|---:|---:|---:|---:|
| No modules | 99,837/s, p99 10.4 ms | 38,473/s, p99 3.6 ms | 119,444/s, p99 7.1 ms | 32,947/s, p99 3.9 ms | 21,823/s, p99 10.5 ms | 42,891/s, p99 3.2 ms |
| API key | 92,123/s, p99 12.3 ms | 26,538/s, p99 7.3 ms | 81,244/s, p99 11.3 ms | 28,705/s, p99 4.2 ms | n/a | 33,825/s, p99 3.6 ms |
| API key + per-key rate limit | 88,659/s, p99 8.7 ms | 9,835/s, p99 29.7 ms | 106,252/s, p99 5.1 ms | n/a | n/a | 24,905/s, p99 8.6 ms |
| Per-IP rate limit | 98,434/s, p99 7.1 ms | 10,240/s, p99 27.3 ms | 97,144/s, p99 12.3 ms | 32,718/s, p99 3.2 ms | 20,865/s, p99 10.9 ms | 29,384/s, p99 5.2 ms |
| Route-wide rate limit | 98,052/s, p99 11.2 ms | 11,379/s, p99 26.9 ms | 107,163/s, p99 11.2 ms | 31,411/s, p99 4.4 ms | 21,884/s, p99 10.6 ms | 31,065/s, p99 4.9 ms |
| IP allow list | 97,074/s, p99 12.1 ms | 35,001/s, p99 5.2 ms | 99,893/s, p99 12.3 ms | 31,745/s, p99 3.7 ms | 20,188/s, p99 11.5 ms | 40,405/s, p99 3.5 ms |
| CORS | 101,729/s, p99 10.9 ms | 33,929/s, p99 5.3 ms | 81,947/s, p99 10.1 ms | 33,154/s, p99 3.4 ms | 21,068/s, p99 10.8 ms | 34,104/s, p99 4.5 ms |
| Request header changes | 100,663/s, p99 9.2 ms | 26,012/s, p99 6.8 ms | 98,605/s, p99 12.3 ms | 27,849/s, p99 5.0 ms | 20,472/s, p99 11.5 ms | 37,820/s, p99 3.2 ms |
| Response header changes | 114,509/s, p99 7.9 ms | 32,129/s, p99 5.0 ms | 105,188/s, p99 8.9 ms | 30,809/s, p99 3.9 ms | 21,149/s, p99 11.0 ms | 43,698/s, p99 3.2 ms |
| Path rewrite | 105,602/s, p99 9.1 ms | 40,561/s, p99 3.7 ms | 93,314/s, p99 12.3 ms | 35,329/s, p99 2.9 ms | 22,258/s, p99 10.3 ms | 39,301/s, p99 3.9 ms |
| Access log | 107,164/s, p99 4.5 ms | 36,425/s, p99 3.8 ms | 111,816/s, p99 10.6 ms | 30,834/s, p99 3.3 ms | 15,895/s, p99 13.9 ms | 40,792/s, p99 5.3 ms |
| OpenAPI request checks | 113,487/s, p99 4.4 ms | n/a | n/a | n/a | n/a | n/a |
| Response cache (hits) | 75,564/s, p99 12.4 ms | 39,982/s, p99 7.4 ms | 78,954/s, p99 12.4 ms | n/a | n/a | 63,297/s, p99 3.1 ms |
| 8 KiB JSON, not compressed | 76,744/s, p99 6.7 ms | 36,096/s, p99 4.2 ms | 74,725/s, p99 2.2 ms | 29,836/s, p99 4.0 ms | 21,247/s, p99 10.5 ms | 39,838/s, p99 3.9 ms |
| 8 KiB JSON, gzip | 25,159/s, p99 3.6 ms | 20,611/s, p99 6.1 ms | 27,644/s, p99 5.4 ms | 16,131/s, p99 7.2 ms | 15,817/s, p99 12.7 ms | 20,396/s, p99 5.9 ms |
| 8 KiB JSON, brotli | 14,044/s, p99 6.7 ms | n/a | n/a | 12,229/s, p99 9.2 ms | 6,667/s, p99 24.0 ms | n/a |
| 8 KiB JSON, cached, gzip | 76,331/s, p99 12.4 ms | 16,244/s, p99 8.8 ms | 27,457/s, p99 3.2 ms | n/a | n/a | 17,442/s, p99 8.1 ms |
| 8 KiB JSON, cached, brotli | 68,816/s, p99 12.5 ms | n/a | n/a | n/a | n/a | n/a |

Ceiling of this machine (oha straight to the upstream, no gateway): 109,966/s. Gateways close to it are limited by the load generator, not by themselves.
