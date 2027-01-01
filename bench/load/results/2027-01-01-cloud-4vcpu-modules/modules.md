| Module | dwarpal | kong | nginx |
|---|---:|---:|---:|
| No modules | 99,982/s, p99 12.3 ms | 40,404/s, p99 3.5 ms | 100,365/s, p99 11.1 ms |
| API key | 105,983/s, p99 12.2 ms | 29,788/s, p99 6.5 ms | 102,610/s, p99 9.3 ms |
| API key + per-key rate limit | 96,563/s, p99 7.8 ms | 10,820/s, p99 28.5 ms | 94,501/s, p99 8.5 ms |
| Per-IP rate limit | 98,191/s, p99 12.3 ms | 13,293/s, p99 24.0 ms | 90,959/s, p99 12.1 ms |
| Route-wide rate limit | 101,864/s, p99 10.4 ms | 10,923/s, p99 26.7 ms | 97,016/s, p99 12.3 ms |
| IP allow list | 99,124/s, p99 12.3 ms | 33,481/s, p99 6.1 ms | 99,693/s, p99 12.3 ms |
| CORS | 92,090/s, p99 12.2 ms | 34,624/s, p99 5.2 ms | 100,165/s, p99 10.4 ms |
| Request header changes | 102,920/s, p99 10.0 ms | 27,406/s, p99 7.6 ms | 100,427/s, p99 12.3 ms |
| Response header changes | 101,509/s, p99 12.2 ms | 33,084/s, p99 5.1 ms | 99,601/s, p99 11.3 ms |
| Path rewrite | 105,040/s, p99 9.5 ms | 37,453/s, p99 4.5 ms | 98,535/s, p99 12.3 ms |
| Access log | 96,251/s, p99 8.7 ms | 37,523/s, p99 4.5 ms | 104,583/s, p99 11.0 ms |
| OpenAPI request checks | 107,039/s, p99 9.2 ms | n/a | n/a |
| Response cache (hits) | 75,784/s, p99 12.4 ms | 39,339/s, p99 6.9 ms | 79,364/s, p99 12.4 ms |
| 8 KiB JSON, not compressed | 72,672/s, p99 2.8 ms | 34,503/s, p99 4.3 ms | 75,734/s, p99 3.5 ms |
| 8 KiB JSON, gzip | 22,429/s, p99 12.4 ms | 18,188/s, p99 9.0 ms | 28,065/s, p99 4.0 ms |
| 8 KiB JSON, brotli | 12,375/s, p99 9.6 ms | n/a | n/a |

Ceiling of this machine (oha straight to the upstream, no gateway): 114,724/s. Gateways close to it are limited by the load generator, not by themselves.
