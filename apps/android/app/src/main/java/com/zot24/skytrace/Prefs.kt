package com.zot24.skytrace

import android.content.Context
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.intPreferencesKey
import androidx.datastore.preferences.core.longPreferencesKey
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.core.stringSetPreferencesKey
import androidx.datastore.preferences.preferencesDataStore

internal val Context.skyStore by preferencesDataStore("skytrace")
internal val keyUrl = stringPreferencesKey("feed_url")
/** Whether the address of [keyUrl] answered `/health` as a Skytrace backend: see [serverVerdict]. */
internal val keyServerVerdict = stringPreferencesKey("server_verdict")
internal val keyCamera = stringPreferencesKey("camera")
internal val keyAircraft = stringSetPreferencesKey("fav_aircraft")
internal val keyAirports = stringSetPreferencesKey("fav_airports")
internal val keyStyle = stringPreferencesKey("map_style")
internal val keyChips = stringSetPreferencesKey("type_chips")
internal val keyLabels = booleanPreferencesKey("callsign_labels")
internal val keyRadar = booleanPreferencesKey("weather_radar")
/** Notifications when a starred aircraft takes off or lands. Off until turned on in About. */
internal val keyAlerts = booleanPreferencesKey("favourite_alerts")
/** What the last background check saw of each starred aircraft; see [encodeAlertMemory]. */
internal val keyAlertMemory = stringPreferencesKey("favourite_alert_memory")
internal val keyWidgetSnapshot = stringPreferencesKey("widget_snapshot")
internal val keyWidgetUpdated = longPreferencesKey("widget_updated")
internal val keyDebugSynthetic = intPreferencesKey("debug_synthetic")
internal fun sightingKey(hex: String) = stringPreferencesKey(SIGHTING_PREFIX + hex)
