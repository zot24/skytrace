# Contract between the backend and the apps

`fixtures/` holds one real reply of every backend route the Android app and the web app call. The backend's `contract` test in `backend/src/api.rs` builds each reply and fails when it differs from the file. `ContractTest.kt` and `test/contract.test.ts` run the apps' own parsers on the same files.

`urls.json` lists the requests each app makes. The backend test checks that every one routes, and the apps' tests check that their URL builders make them. The web app's search and history paths are written inline in `src/searchbox.ts` and `src/main.ts`, so only the backend test covers those two.

After a reply changes on purpose, write the files again and run the apps' tests:

```bash
(cd backend && SKYTRACE_WRITE_FIXTURES=1 cargo test contract)
npm test
(cd apps/android && ./gradlew testDebugUnitTest)
```
