# skytrace for Android

Jetpack Compose map of the same `/api/planes` feed as the web app.

## Build

Use JDK 21, Android platform 35, and build-tools 35.0.0.

```bash
export JAVA_HOME=/path/to/jdk-21
export ANDROID_HOME=/path/to/android-sdk
cd apps/android
./gradlew assembleDebug testDebugUnitTest
```

The debug APK is `app/build/outputs/apk/debug/app-debug.apk`.

The app talks to the Skytrace backend (`https://skytrace.skylog.lat/v2/point/{lat}/{lon}/{nm}` around the view, about every 5 s, backing off on errors and honouring `Retry-After`). It also asks at once when the map settles somewhere new (more than 15% of the area it would ask for was not in the last request), when a search or the location button moves the camera, and when the refresh button is tapped. Those early requests keep 1 s apart, wait out the backoff while the server is failing, and reach a failing server at most every 5 s from the refresh button. The backend only starts watching a place when someone asks for it, so a first reply that is empty, or whose flying aircraft have a median position age over 15 s, is asked again after 2 s and 3 s. Parked aircraft are left out of that median: their positions can be hours old and still right. The backend answers in adsb.lol's shape, so `https://api.adsb.lol` also works as the feed URL, without flight tracks or take-off times. An address saved earlier in About is kept. Tap the credit line to open About and change the feed URL. Cleartext HTTP is allowed only for `10.0.2.2`, `localhost`, and `127.0.0.1`.

The location button asks for coarse location on its first tap. It takes one fix from Android's `LocationManager`, centres the map there and marks it with a dot. Nothing listens afterwards, the fix is kept in memory only, and it reaches the network only as the centre of the usual area request.

Airport search reads `public/airports.json`. The Gradle build copies that file into the app assets.

Favourites for airports and aircraft stay on the device in DataStore. There is no account.

## Aircraft icons

Aircraft icons based on Pinhead by Quincy Morgan (CC0 1.0), https://github.com/waysidemapping/pinhead

A known ICAO type code picks the silhouette. A missing or unknown type uses the ADS-B emitter category. The category comes from adsb.lol's `category` field. A known type wins over the category.

| Input | Silhouette |
| --- | --- |
| A388, A359, A310, B744, B77W, B789 | Wide body |
| A319, A320, B738 | Narrow body |
| E75L, CRJ9, BCS1 | Regional jet |
| C56X, GLEX | Bizjet |
| AT76, DH8D | Turboprop |
| C172 | Light piston |
| R22, R44 | Helicopter, light |
| H60, emitter category A7 | Helicopter, medium |
| H47 | Helicopter, heavy |
| Emitter category A5 or A4 | Wide body |
| Emitter category A3, or no type and no category | Narrow body |
| Emitter category A2 | Regional jet |
| Emitter category A6 | Bizjet |
| Emitter category A1 | Light piston |

Category A7 is drawn as a medium helicopter. The category does not carry a weight class.

## Motion

Every frame dead-reckons from the last fresh ground speed and track. A new fix eases in over 1 second, so the icon does not jump. A stale payload or HTTP 429 does not refresh that fix and does not remove aircraft. Full opacity lasts 60 seconds from the last fresh fix. The icon then fades over 10 seconds and is removed. A fresh snapshot removes aircraft that are no longer in the feed.
