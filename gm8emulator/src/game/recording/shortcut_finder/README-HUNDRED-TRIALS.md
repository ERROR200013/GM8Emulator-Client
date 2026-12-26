# Проверка Bruteforcer на I wanna challenge 100 trials!!

Используйте локальную копию оригинальной игры. Игровые ресурсы, готовые записи и сохранения не входят в исходники.

## Сборка

В корне OpenGMK запустите `build-opengmk.bat`. Результат обычной сборки: `target/release/gm8emulator.exe`. Бинарник тестового стенда из `target/release/deps` не является приложением редактора.

## Воспроизведение проверки (PowerShell)

Укажите абсолютный путь к локальному EXE игры. Желательно использовать отдельную копию игровой папки и новый каталог отчёта, а не каталог текущей игры.

```powershell
$env:HT_EXE = 'D:\Fangames-Test\HundredTrials\Trials.exe'
$env:HT_OUT = "$PWD\target\hundred-trials-run.gmtas"
$env:HT_LIMIT = '180' # бюджет поиска на одну комнату, в секундах
cargo test --release -p gm8emulator --bin gm8emulator hundred_trials_native_run -- --ignored --nocapture --test-threads=1
```

- Без `HT_FROM` вход начинается с титульного экрана. Стенд начинает на Medium, выбирает цели и запускает именно Bruteforcer; Explore в этой проверке не используется.
- После реального перехода сохраняются запись и копия с номером кадра. `HT_STOP` завершает проверку в указанной комнате, но не означает, что пройдена вся игра. Для полного результата нужен естественный выход в финальную комнату 272.
- Чтобы независимо перепроверить запись с нуля, укажите её в `HT_FROM` и номер ожидаемой конечной комнаты в `HT_VERIFY`, затем повторите ту же команду. Проверка проигрывает нажатия с самого начала, а не загружает состояние из середины игры. Уберите `HT_VERIFY`, чтобы продолжать искать путь.
- `HT_TRIM_FRAMES` оставляет указанное число начальных кадров записи, не меняя игру или сохранения. `HT_TRACE_DIV=1` включает диагностику первого расхождения и нативных коллизий в тестовом бинарнике.
- `*.partial.gmtas` на остановке поиска не подтверждает прохождение. Указывайте отдельно реальный достигнутый этап, наличие промежуточных целей и результат независимого повтора.

## Как устроен поиск

- Одинаковые на вид порталы могут вести в разные комнаты. Для двери с активацией поиск нажимает вверх и дожидается настоящего перехода.
- Для движущихся ловушек сравниваются позиции и маски на нескольких полных циклах. Найденный маршрут всё равно проверяется в игре.
- Кнопки изменяют состояние комнаты в самой игре; поиск ждёт остановки ворот и учитывает новую геометрию.
- Если выход появляется только после босса, перебираются игровые нажатия. Здоровье врага читается для сравнения вариантов; урон всегда наносит настоящая пуля.
- Если длинный маршрут не нашёлся за один поиск, проверенный игрой участок можно использовать для продолжения. Нажатия сохраняются, а промежуточный успех не считается победой.

## Independent stage audit

With `HT_VERIFY` and `HT_FROM`, the test fixture replays normal recorded inputs from the title and logs the first frame on which the player and a numbered stage sign occupy the same visible camera sector. These observations are not used to select inputs. To require the full clear rather than a partial checkpoint, set `HT_VERIFY=272` and `HT_REQUIRE_ALL_STAGES=1`; the run must finish alive and the observed set must contain all numbers 1 through 100.

The solver can use physical checkpoint locations in dense multi-screen rooms. It computes a sequence of connected camera sectors from collision geometry, then searches for each intermediate landing. It does not enter coordinates from a walkthrough, load game saves, or replace the final door with a point. Every leg is replayed with native movement, collision and input handling.

On rooms with rotating platforms the forecast retains fractional carriage and descent speed; waiting is a real input. Phased solid gates use the actual current alarm and full/empty sprite masks. For bullet-breakable walls, the planner can propose a route through a wall but the real replay must destroy it before the route is accepted.

## Forward-door route regression

For a known entry checkpoint, time the first actual native room transition, not pixel distance to the door. Use fresh output filenames; the input checkpoint is only read. For trial 84 the archived entry is input frame 51712 in room 253 and the forward door leads to room 256. Do not set `HT_VIA` or `HT_VERIFY` for the autonomous search:

```powershell
$env:HT_EXE = (Resolve-Path 'target/hundred-trials/input/Trials.exe').Path
$env:HT_FROM = (Resolve-Path 'target/hundred-trials/evidence/u18a.51712.gmtas').Path
$env:HT_OUT = Join-Path $env:TEMP ("trial84-" + [guid]::NewGuid() + ".gmtas")
$env:HT_STOP = '256'
$env:HT_LIMIT = '300'
$env:HT_MAX_ADDED_FRAMES = '163'
cargo +stable test --offline --locked --release -p gm8emulator --bin gm8emulator hundred_trials_native_run -- --ignored --nocapture --test-threads=1
```

With a fresh process, set `HT_FROM` to that output and `HT_VERIFY=256` for a separate replay from the title. The historical route took 697 ticks; a candidate is accepted only if it completes the transition alive. The endgame is a bounded search over alternative input timings, not a proof of global optimality.
