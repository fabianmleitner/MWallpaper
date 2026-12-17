# Bildwechsel – Messung am 17.12.2026

Windows 11 24H2, zwei virtuelle Desktops und drei Bildschirme. Zwei Durchgänge mit Win + Strg + Pfeil rechts und zurück. Die App lief im Infobereich mit den vorhandenen Profilen. Der SHA-256-Hash der Profildatei blieb gleich.

| Ziel | Tastenkürzel bis Registry¹ | Reaktion² | Profil anwenden³ | Davon Windows-Aufrufe | Schreibaufrufe |
|---|---:|---:|---:|---:|---:|
| Desktop 2 | 192,8 ms | 0,992 ms | 146,750 ms | 146,357 ms | 0 |
| Desktop 1 | 78,9 ms | 1,015 ms | 10,104 ms | 8,903 ms | 3 |
| Desktop 2 | 168,4 ms | 0,698 ms | 17,965 ms | 17,862 ms | 1 |
| Desktop 1 | 78,0 ms | 0,803 ms | 8,246 ms | 7,550 ms | 3 |

1. Separater PowerShell-Test mit wiederholtem Lesen von CurrentVirtualDesktop. Diese Näherung enthält die Wartezeit des Messprozesses. Die Messintervalle überlappen sich teilweise und sollten nicht addiert werden.
2. Zeit vom erneuten Aktivieren der Registry-Benachrichtigung im Beobachter bis zum Start der Profilverarbeitung. Die Zeit bis zum Aufwecken des Beobachters ist nicht erfasst.
3. Dauer bis zur Rückkehr der API-Aufrufe, einschließlich der Prüfung, ob eine Änderung erforderlich ist. Keine Messung des sichtbaren Bildaufbaus oder der Desktopanimation. Bei allen acht späteren Kontrollläufen waren keine weiteren Schreibaufrufe nötig.

## Einordnung

Die bisherige Version prüfte alle 350 ms und wartete ab Erkennung mindestens 450 ms bis zum nächsten passenden Prüftermin. Bei regelmäßigem Takt ergaben sich rechnerisch 700 bis 1.050 ms bis zum ersten Versuch, zuzüglich möglicher Verzögerungen durch Vorschauen. Dies ist eine Herleitung aus dem alten Quellcode, kein gemessener Vergleich.

Die neue Version startet direkt auf ein Registry-Ereignis. Die nachgelagerten Kontrollen nach etwa 220 und weiteren 850 ms fangen nachträgliche Änderungen durch Windows ab. Eine zusätzliche Prüfung alle fünf Sekunden dient als Rückfall und erkennt Änderungen der Bildschirmkonfiguration.

Bei den beiden Wechseln mit drei Schreibaufrufen entfielen 88 bzw. 92 Prozent der Anwendungszeit auf die Windows-Schnittstelle IDesktopWallpaper. Selbst ohne übrige Rechenarbeit der App blieben bei denselben Aufrufen die gemessenen Windows-Zeiten. Das belegt den Engpass dieser Stichprobe. Vier Wechsel erlauben keine Aussage über ein absolutes Geschwindigkeitslimit.

## Nachmessen

Die Rohdaten stehen in [Messwerte.log](Messwerte.log). Für weitere Messungen Bildwechsel im Infobereich beenden und Bildwechsel.exe mit den Parametern /trace /tray starten. Das Protokoll liegt unter %LOCALAPPDATA%\Bildwechsel\switch.log. Im normalen Betrieb ist die Protokollierung aus. Die Einträge apply und shell gehören zum selben Durchlauf. dispatch wird unmittelbar danach protokolliert. verify bezeichnet die Nachkontrollen.
