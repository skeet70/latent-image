module Main where

import Control.Exception
import Control.Monad (unless, when)
import qualified Data.ByteString as B
import Numeric (showHex)
import Data.Time.Clock (getCurrentTime)
import Data.Time.Format (defaultTimeLocale, formatTime)
import System.Directory
import System.Environment
import System.Exit (exitFailure)
import System.FilePath
import System.IO (hPutStrLn, stderr, stdout, hFlush)
import System.Posix.Files (setFileMode)
import System.Posix.IO
import System.Posix.Unistd (fileSynchronise)
import FujiAF.Transport
import FujiAF.Identify
import FujiAF.Read
import FujiAF.EndSetting
import FujiAF.Probe
import FujiAF.Log
import FujiAF.BootRom
import FujiAF.Area2
import FujiAF.ArmAutoAct
import FujiAF.CodeProbe
import FujiAF.DumpRam
import FujiAF.ReadMedia
import FujiAF.Straps
import FujiAF.Ownership
import FujiAF.StoredGate
import FujiAF.Routes
import FujiAF.ReadRam
import FujiAF.ReadRamArchive (checkBodyBStockPair, checkBodyBStockPre, readRamPayloads)
import FujiAF.WatchRam
import FujiAF.ReadBulk
import FujiAF.RamPush
import FujiAF.KeyPress (HoldMs, Key, KeyPressOutcome(..), keyName, keyPressArguments, keyPressResultLine, runKeyPress)
import FujiAF.PlanDocument (privateRegular, readPlanFile, readRoutePlanFile)
import FujiAF.AdjustmentTables (sha256Of)
import FujiAF.JSON (encodeCanonical)
import qualified FujiAF.ReadPlan as Plan
import FujiAF.Native (nativeApi)
import FujiAF.Rehearsal
import qualified FujiAF.Broker as P
import RamPushReviewedPins (reviewedContract)
import RamPushCcReviewedPins (reviewedCcContract)
import RamPushCcIconReviewedPins (reviewedCcIconContract)
import RamPushToggleReviewedPins (reviewedToggleContract)

data RouteSource = RoutesFixed | RoutesDerived FilePath
data Operation = Identify | ReadConfig FilePath | EndSetting | ProbeRam | ReadLog | ProbeBootRom | ProbeArea2 | ProbeStraps | ProbeCode | ProbeOwnership | ProbeRoutes RouteSource | DumpRam DumpSegment | ReadMedia | ArmAutoAct DeviceStart | CommitF7 CommitDirection FilePath | WatchRam FilePath Int | ReadRam FilePath (Maybe (Int,Int)) | ProbeSdHost (Maybe (Int,Int)) | ReadBulk Int Int | RamAlloc Int | RamRelink FilePath | RamPush FilePath FilePath | RamFree FilePath | RamUnload FilePath | PressKey Key HoldMs
data Command = Help | Live Operation (Maybe FilePath) | Rehearse Operation
  | RehearseRamArchive FilePath FilePath FilePath | CheckBodyBStockPre FilePath FilePath FilePath
  | CheckBodyBStock FilePath FilePath FilePath String FilePath FilePath
  | DebugFlag DebugFlagStep (Maybe FilePath) | RamSession String PinPolicy Payload (Maybe FilePath)
  | RehearseTask1 FilePath

-- | The guided debug-flag steps, each built from read-config or commit-f7.
data DebugFlagStep = FlagStatus | FlagBackup | FlagEnable | FlagDisable

-- | Whether a ram-session requires the relink to match the compiled pins.
data PinPolicy = RequirePins | WaivePins | FreezeTask1 FilePath

operationName :: Operation -> String
operationName Identify = "identify"
operationName (ReadConfig _) = "read-config"
operationName EndSetting = "end-setting"
operationName ProbeRam = "probe-ram"
operationName ReadLog = "read-log"
operationName ProbeBootRom = "probe-bootrom"
operationName ProbeArea2 = "probe-area2"
operationName ProbeStraps = "probe-straps"
operationName ProbeCode = "probe-code"
operationName ProbeOwnership = "probe-ownership"
operationName (ProbeRoutes _) = "probe-routes"
operationName (DumpRam segment) = "dump-ram-" ++ segmentName segment
operationName ReadMedia = "read-media"
operationName (ArmAutoAct _) = "arm-auto-act"
operationName (CommitF7 direction _) = directionName direction
operationName (ReadRam _ _) = "read-ram"
operationName (WatchRam _ _) = "watch-ram"
operationName (ProbeSdHost _) = "probe-sd-host"
operationName (ReadBulk _ _) = "read-bulk"

operationName (RamAlloc _) = "ram-alloc"
operationName (RamRelink _) = "ram-relink"
operationName (RamPush _ _) = "ram-push"
operationName (RamFree _) = "ram-free"
operationName (RamUnload _) = "ram-unload"
operationName (PressKey key _) = "press-key-"++keyName key
main :: IO ()
main = (getArgs >>= run) `catch` \(e::SomeException) -> hPutStrLn stderr ("camera: "++displayException e) >> exitFailure

run :: [String] -> IO ()
run arguments = maybe (P.reject "unsupported command; see --help") dispatch (parse arguments)

parse :: [String] -> Maybe Command
parse ["--help"] = Just Help
parse ("identify":rest) = Live Identify <$> output rest
parse ("read-config":plan:rest) = Live (ReadConfig plan) <$> output rest
parse ("end-setting":rest) = Live EndSetting <$> output rest
parse ("probe-ram":rest) = Live ProbeRam <$> output rest
parse ("read-log":rest) = Live ReadLog <$> output rest
parse ("probe-bootrom":rest) = Live ProbeBootRom <$> output rest
parse ("probe-area2":rest) = Live ProbeArea2 <$> output rest
parse ("probe-straps":rest) = Live ProbeStraps <$> output rest
parse ("probe-code":rest) = Live ProbeCode <$> output rest
parse ("probe-ownership":rest) = Live ProbeOwnership <$> output rest
parse ("probe-routes":"fixed":rest) = Live (ProbeRoutes RoutesFixed) <$> output rest
parse ("probe-routes":"derived":plan:rest) = Live (ProbeRoutes (RoutesDerived plan)) <$> output rest
parse ("dump-ram":tokens) = (\(segment,directory) -> Live (DumpRam segment) directory) <$> dumpSegmentArguments tokens
parse ("read-media":rest) = Live ReadMedia <$> output rest
parse ("arm-auto-act":"--wait-for-device":rest) = Live (ArmAutoAct WaitForDevice) <$> output rest
parse ("arm-auto-act":rest) = Live (ArmAutoAct RequirePresent) <$> output rest
parse ("commit-f7-enable":reference:rest) = Live (CommitF7 EnableStoredGate reference) <$> output rest
parse ("commit-f7-restore":reference:rest) = Live (CommitF7 RestoreStoredGate reference) <$> output rest
parse ("read-ram":tokens) = (\(plan,pacing,directory) -> Live (ReadRam plan pacing) directory) <$> readRamArguments tokens
parse ("watch-ram":tokens) = (\(plan,seconds,directory) -> Live (WatchRam plan seconds) directory) <$> watchRamArguments tokens
parse ("probe-sd-host":tokens) = (\(pacing,directory) -> Live (ProbeSdHost pacing) directory) <$> pacingArguments tokens
parse ("read-bulk":tokens) = (\(address,size,directory) -> Live (ReadBulk address size) directory) <$> readBulkArguments tokens
parse ("ram-alloc":tokens) = (\(size,directory) -> Live (RamAlloc size) directory) <$> ramAllocArguments tokens
parse ("ram-relink":tokens) = (\(state,directory) -> Live (RamRelink state) (Just directory)) <$> ramRelinkArguments tokens
parse ("ram-push":tokens) = (\(state,manifest,directory) -> Live (RamPush state manifest) directory) <$> ramPushArguments tokens
parse ("ram-free":tokens) = (\(state,directory) -> Live (RamFree state) directory) <$> ramFreeArguments tokens
parse ("ram-unload":tokens) = (\(state,directory) -> Live (RamUnload state) directory) <$> ramUnloadArguments tokens
parse ("press-key":tokens) = (\(key,hold,directory) -> Live (PressKey key hold) directory) <$> keyPressArguments tokens
parse ["rehearse","identify"] = Just (Rehearse Identify)
parse ["rehearse","read-config",plan] = Just (Rehearse (ReadConfig plan))
parse ["rehearse","end-setting"] = Just (Rehearse EndSetting)
parse ["rehearse","probe-ram"] = Just (Rehearse ProbeRam)
parse ["rehearse","read-log"] = Just (Rehearse ReadLog)
parse ["rehearse","probe-bootrom"] = Just (Rehearse ProbeBootRom)
parse ["rehearse","probe-area2"] = Just (Rehearse ProbeArea2)
parse ["rehearse","probe-straps"] = Just (Rehearse ProbeStraps)
parse ["rehearse","probe-code"] = Just (Rehearse ProbeCode)
parse ["rehearse","probe-ownership"] = Just (Rehearse ProbeOwnership)
parse ["rehearse","probe-routes","fixed"] = Just (Rehearse (ProbeRoutes RoutesFixed))
parse ["rehearse","probe-routes","derived",plan] = Just (Rehearse (ProbeRoutes (RoutesDerived plan)))
parse ["rehearse","dump-ram",name] = Rehearse . DumpRam <$> readSegment name
parse ["rehearse","read-media"] = Just (Rehearse ReadMedia)
parse ["rehearse","arm-auto-act"] = Just (Rehearse (ArmAutoAct RequirePresent))
parse ["rehearse","commit-f7-enable",reference] = Just (Rehearse (CommitF7 EnableStoredGate reference))
parse ["rehearse","commit-f7-restore",reference] = Just (Rehearse (CommitF7 RestoreStoredGate reference))
parse ["rehearse","read-ram",plan,"--reply-archive",source,directory] = Just (RehearseRamArchive plan source directory)
parse ["check-body-b-stock-pre",plan,manifest,pre] = Just (CheckBodyBStockPre plan manifest pre)
parse ["check-body-b-stock-restoration",plan,manifest,receipt,digest,pre,post] =
  Just (CheckBodyBStock plan manifest receipt digest pre post)
parse ("rehearse":"read-ram":tokens) = case readRamArguments tokens of
  Just (plan,pacing,Nothing) -> Just (Rehearse (ReadRam plan pacing))
  _ -> Nothing
parse ("rehearse":"watch-ram":tokens) = case watchRamArguments tokens of
  Just (plan,seconds,Nothing) -> Just (Rehearse (WatchRam plan seconds))
  _ -> Nothing
parse ("rehearse":"probe-sd-host":tokens) = case pacingArguments tokens of
  Just (pacing,Nothing) -> Just (Rehearse (ProbeSdHost pacing))
  _ -> Nothing
parse ("rehearse":"read-bulk":tokens) = case readBulkArguments tokens of
  Just (address,size,Nothing) -> Just (Rehearse (ReadBulk address size))
  _ -> Nothing
parse ["rehearse","ram-alloc",size] = case ramAllocArguments [size] of
  Just (bytes,Nothing) -> Just (Rehearse (RamAlloc bytes))
  _ -> Nothing
parse ["rehearse","ram-push",state,manifest] = Just (Rehearse (RamPush state manifest))
parse ["rehearse","ram-free",state] = Just (Rehearse (RamFree state))
parse ["rehearse","ram-unload",state] = Just (Rehearse (RamUnload state))
parse ("rehearse":"press-key":tokens) = case keyPressArguments tokens of
  Just (key,hold,Nothing) -> Just (Rehearse (PressKey key hold))
  _ -> Nothing
parse ("debug-flag":step:rest) = DebugFlag <$> debugFlagStep step <*> output rest
parse ["rehearse","ram-session","task1-attempt",freeze] = Just (RehearseTask1 freeze)
parse ("ram-session":"task1-attempt":freeze:rest) =
  RamSession "task1-attempt" (FreezeTask1 freeze) task1Payload <$> output rest
parse ("ram-session":"experiment":name:rest) = RamSession ("experiment-"++name) WaivePins <$> experimentSession name <*> output rest
parse ("ram-session":kind:"--waive-pins":rest) = RamSession kind WaivePins <$> sessionPayload kind <*> output rest
parse ("ram-session":kind:rest) = RamSession kind RequirePins <$> sessionPayload kind <*> output rest
parse _ = Nothing

output :: [String] -> Maybe (Maybe FilePath)
output [] = Just Nothing
output [directory] = Just (Just directory)
output _ = Nothing

debugFlagStep :: String -> Maybe DebugFlagStep
debugFlagStep step = lookup step [("status",FlagStatus),("backup",FlagBackup),("enable",FlagEnable),("disable",FlagDisable)]

-- | The payload kinds a ram-session pushes, by name; the AF ring has no live contract.
sessionPayloads :: [(String, Payload)]
sessionPayloads =
  [ ("recipe-bank", bankD3Payload)
  , ("classic-chrome", classicChromePayload)
  , ("classic-chrome-icon", classicChromeIconPayload)
  , ("usb-toggle", usbTogglePayload)
  ]

sessionPayload :: String -> Maybe Payload
sessionPayload kind = lookup kind sessionPayloads

task1Payload :: Payload
task1Payload = experimentPayload "dispatch_task_endpoint"

-- | The experiment under experiments/NAME; NAME is a directory name of
-- lowercase letters, digits, '-' and '_'.
experimentSession :: String -> Maybe Payload
experimentSession name
  | not (null name) && all (`elem` (['a'..'z'] ++ ['0'..'9'] ++ "-_")) name = Just (experimentPayload name)
  | otherwise = Nothing

dispatch :: Command -> IO ()
dispatch Help = putStr $ unlines
  [ "fuji-af camera: the closed X-M1 service operations and their offline rehearsal"
  , "identify [OUTDIR]              product identity over C0/D0 tag 4/D1/C4"
  , "read-config PLAN_JSON [OUTDIR] bounded adjustment-area read of the plan's windows"
  , "end-setting [OUTDIR]           the fixed POWER OFF End Setting candidate, no C4"
  , "probe-ram [OUTDIR]             the gate enable, fixed RAM probe list and restore"
  , "read-log [OUTDIR]              the fixed 0x400a0800 log store windows, gate enable and restore"
  , "probe-bootrom [OUTDIR]         the fixed boot-ROM window list: the 0x80000000 lead range, the 0x80004000 repeat block, the 0x80008000 period probe and the 0x00000000 handoff window, gate enable and restore"
  , "probe-area2 [OUTDIR]           the fixed area-2 evidence windows, gate enable and restore"
  , "probe-straps [OUTDIR]          the fixed capture: the 0x400a0000 port mirror, the 0x80010000 and 0x80100000 alias windows and the 0xfff89014/0xfff98000 strap registers, gate enable and restore"
  , "probe-code [OUTDIR]             the seven windows covering the G3 stock native-case closure, gate enable and restore"
  , "probe-ownership [OUTDIR]        the fixed ownership capture: the semaphore-namespace table windows 0x0093e600-0x0093e900 and the bump-allocator cursor windows 0x00829900/0x00829a00, gate enable and restore"
  , "probe-routes fixed [OUTDIR]     the class descriptor table and adjacent objects at 0x0096bd20 (256 B, two requests) and the allocation-search cursor cell 0x00a0f86c (4 B), gate enable and restore"
  , "probe-routes derived PLAN_JSON [OUTDIR] the phase-2 RAM window list the plan file names, read one request per short window and two per 256-byte window, gate enable and restore"
  , "dump-ram SEGMENT [OUTDIR]      one named fixed RAM segment, gate enable and restore"
  , "read-media [OUTDIR]            one bounded raw storage read of the two area-2 banks, one request per bank: the cache snapshot, the gate, the state precondition, the map header (start word and entry count) and the two map entries at their own addresses, then per bank the map-derived selector, the result poll and the bank capture, with the disarm and restores on every exit path"
  , "arm-auto-act [--wait-for-device] [OUTDIR] the reviewed AUTO_ACT preconditions, arm and readback, first/end boot ticks and bounded witness watch, gate restore and C4; --wait-for-device polls for up to 120 s before the session; end by supply cut"
  , "commit-f7-enable REFERENCE_BIN [OUTDIR] stores adjustment index 0xf7 = 0x01 through the whole-area commit, which also stores 0x80 = 0x22, 0x81 = 0xff and every other cache byte: identity, start windows equal to the private at-rest window-0 capture REFERENCE_BIN outside 0x80/0x81/0xf7 with 0xa2 = 0, state precondition, 0xf7 write, 0x81 = 0xff arm, 0x80 = 0x22 trigger with its reply held up to 33 s, bounded result poll, 0x80 = 0x33 disarm, C4. Afterwards every ordinary-boot USB attach starts ff80 service mode 3 instead of PTP, runs a 41 MB 0xff fill and gives any host the debug RAM write, and a cable at a button-less boot gives mode 3; an ordinary firmware update with its refresh flags set returns 0xf7/0x80/0x81 to 0x00 and is the only reverse route not marked unproved; whether a jig session starts with 0xf7 stored, for verification or restore, is unproved. End by dummy-battery supply cut unless the result says to wait"
  , "commit-f7-restore REFERENCE_BIN [OUTDIR] the same sequence from stored 0xf7 = 0x01, storing 0xf7 = 0x00; stored 0x80 stays 0x22; needs a session to start with 0xf7 stored, which is unproved"
  , "read-ram PLAN_JSON [--repeat N --interval-ms M] [OUTDIR] read-only RAM watch on a body with 0xf7 already nonzero, in a jig boot or an ordinary boot's ff80 route: identity, config window 0x000000 refused unless 0xf7 != 0, then one 0x200001 function 2 request per plan window (1..248 bytes) for N passes M ms apart (N 1..600, M 100..10000, N * windows <= 2032), C4; no write is sent. Follow the ending for the booted image."
  , "watch-ram PLAN_JSON --seconds N [OUTDIR] read-ram's session over 1..4 windows of 1..16 bytes, read round after round without a pause for N seconds (1..120) or until a read fails, which ends the watch without an error; prints WATCHING after the first round; no write sent"
  , "probe-sd-host [--repeat N --interval-ms M] [OUTDIR] read-only capture of the SD slot's host-controller registers on a body with 0xf7 already nonzero: identity, config window 0x000000 refused unless 0xf7 != 0, then per pass 0xfff50000 +0x00 (32 B), +0x24 (6 B), +0x2c (16 B) and +0x3e (2 B), never the +0x20 data port, for N passes M ms apart (N 1..508, M 100..10000), C4; no write is sent"
  , "read-bulk ADDRESS LENGTH [OUTDIR] read one DRAM window through the stock ff80 bulk path on a body with 0xf7 already nonzero: identity, config window 0x000000 refused unless 0xf7 != 0, one 0x450006 tag-0x80 query, a function 2 read pinning the published source pointer 0x4b2ece00, then one E1 and one bulk IN per 1 MiB chunk, C4; ADDRESS is 0x-hex and 4-byte aligned, LENGTH 0x-hex and a multiple of 64, the window inside [0x00000000,0x20000000) or [0x40000000,0x60000000) with its physical end at most 0x0b3f6e00; no write is sent"
  , "ram-alloc SIZE [OUTDIR]       allocate and peer-prepare an X-M1 RAM workspace; SIZE is a payload's fixed bound, 0x1dc98 (recipe bank, D3 and Classic Chrome), 0x1560 (Classic Chrome), 0x21fc (Classic Chrome with icon) or 0xd20 (USB toggle); retain ram-alloc-state.json"
  , "ram-relink STATE OUTDIR        build the reviewed manifest and runtime of the allocation's payload at the retained base with the camera's pinned relinker; no USB"
  , "ram-push STATE MANIFEST [OUTDIR] upload a manifest linked to the retained allocation, install and write ram-push-state.json"
  , "ram-free STATE [OUTDIR]       free a retained allocation that was not installed"
  , "ram-unload STATE [OUTDIR]     rollback and verify the exact active publication set; allocation remains retained"
  , "press-key KEY [--hold-ms N] [OUTDIR] one stock control gesture on a body with 0xf7 nonzero after startup: identity, config gate, callback table and slot, key notification cells 0x0095b074 = 0x0072b680 and 0x00829a0c = 0x0072b210, then one request-buffer bootstrap retarget that publishes the gesture's events on CPU0 through key_release_event 0x006a1c50 (key_release_notification 0x006a1b40 for shutter), each event's output read, N ms after the last pre-hold event (50..1000, default 100), all within 2,000 ms (4,000 ms for shutter), output descriptor restore, C4; KEY is a button (menu-ok, up, down, left, right, disp-back, play, q, fn, movie, subdial-push: press then release), half-press (S1), shutter (S1, S2, S2 release, S1 release) or a dial step taking no hold (dial-up, dial-down, subdial-left, subdial-right)"
  , "debug-flag status [OUTDIR]    read-config of the gate-byte plan; prints adjustment bytes 0xf7, 0x80, 0x81 and 0xa2"
  , "debug-flag backup [OUTDIR]    read-config of the adjustment-42000 plan, the whole adjustment area; keeps window 0x000000 as private-data/debug-flag/reference-000000.bin when none is kept, else requires it to match outside 0x80/0x81/0xf7"
  , "debug-flag enable [OUTDIR]    commit-f7-enable with the kept reference"
  , "debug-flag disable [OUTDIR]   commit-f7-restore with the kept reference"
  , "ram-session KIND [--waive-pins] [OUTDIR] relink KIND at its reference base against the compiled pins, then ram-alloc, ram-relink and ram-push into OUTDIR/alloc, OUTDIR/link and OUTDIR/push; KIND is recipe-bank, classic-chrome, classic-chrome-icon or usb-toggle. --waive-pins skips the source-identity and publication-contract comparison and pushes the relink as built; the builders' own input checks, the bank ELF allowlist, the compiled installer entry offsets and the installer's old-word checks still apply"
  , "ram-session experiment NAME [OUTDIR] the same sequence for the developer experiment in experiments/NAME, which has no pins: hook-site, layout, entry-offset and old-word checks only; remove it by taking out the battery"
  , "ram-session task1-attempt FREEZE [OUTDIR] one Task1 attempt bound to the reviewed actual-base manifest and a single-use identifier"
  , "rehearse ram-session task1-attempt FREEZE validate that exact link without USB or consuming the attempt"
  , "rehearse identify|read-config PLAN_JSON|end-setting|probe-ram|read-log|probe-bootrom|probe-area2|probe-straps|probe-code|probe-ownership|probe-routes fixed|probe-routes derived PLAN_JSON|dump-ram SEGMENT|read-media|arm-auto-act|commit-f7-enable REFERENCE_BIN|commit-f7-restore REFERENCE_BIN|read-ram PLAN_JSON [--repeat N --interval-ms M]|probe-sd-host [--repeat N --interval-ms M]|read-bulk ADDRESS LENGTH|ram-alloc SIZE|ram-push STATE MANIFEST|ram-free STATE|ram-unload STATE|press-key KEY [--hold-ms N]"
  , "rehearse read-ram PLAN_JSON --reply-archive SOURCE OUTDIR replays SOURCE/{config-000000.bin,ram/} through the scripted read-only transport to create a native-format archive"
  , "check-body-b-stock-pre PINNED_PLAN PINNED_MANIFEST PRE_ARCHIVE checks 19 ordinary-stock RAM windows and config window 0 and emits a precheck receipt; offline only"
  , "check-body-b-stock-restoration PINNED_PLAN PINNED_MANIFEST PRE_RECEIPT ACCEPTED_SHA256 PRE_ARCHIVE POST_ARCHIVE compares both complete archives and rebinds the precheck to its accepted receipt; offline only"
  , "--help"
  , "OUTDIR must be absolute and must not exist; it is created with mode 0700."
  , "Without OUTDIR a live operation writes to"
  , "$BUILD_WORKSPACE_DIRECTORY/private-data/sessions/<UTC>-<operation>."
  , "Help and rehearse never enumerate or open USB."
  ]
dispatch (Rehearse Identify) = rehearseIdentify
dispatch (Rehearse (ReadConfig path)) = readPlanFile path >>= rehearseReadConfig
dispatch (Rehearse EndSetting) = rehearseEndSetting
dispatch (Rehearse ProbeRam) = rehearseProbeRam
dispatch (Rehearse ReadLog) = rehearseReadLog
dispatch (Rehearse ProbeBootRom) = rehearseProbeBootRom
dispatch (Rehearse ProbeArea2) = rehearseProbeArea2
dispatch (Rehearse ProbeStraps) = rehearseProbeStraps
dispatch (Rehearse ProbeCode) = rehearseProbeCode
dispatch (Rehearse ProbeOwnership) = rehearseProbeOwnership
dispatch (Rehearse (ProbeRoutes RoutesFixed)) = rehearseProbeRoutesFixed
dispatch (Rehearse (ProbeRoutes (RoutesDerived path))) = readRoutePlanFile path >>= rehearseProbeRoutesDerived
dispatch (Rehearse (DumpRam segment)) = rehearseDumpRam segment
dispatch (Rehearse ReadMedia) = rehearseReadMedia
dispatch (Rehearse (ArmAutoAct _)) = rehearseArmAutoAct
dispatch (Rehearse (CommitF7 direction path)) = do
  reference <- readReferenceWindow path
  putStrLn ("reference: "++path++" sha256="++referenceDigest reference)
  rehearseCommitF7 direction reference
dispatch (Rehearse (ReadRam path pacing)) = ramWatch path pacing >>= rehearseReadRam
dispatch (Rehearse (WatchRam path seconds)) = wordWatch path seconds >>= rehearseWatchRam
dispatch (RehearseRamArchive plan source directory) = do
  watch <- ramWatch plan Nothing
  replies <- readRamPayloads watch source
  path <- resolveNamed "read-ram-rehearsal" (Just directory)
  createOutput path
  rehearseReadRamArchive watch replies path
dispatch (CheckBodyBStockPre plan manifest pre) = checkBodyBStockPre plan manifest pre
dispatch (CheckBodyBStock plan manifest receipt digest pre post) = checkBodyBStockPair plan manifest receipt digest pre post
dispatch (Rehearse (ProbeSdHost pacing)) = sdHostPacedWatch pacing >>= rehearseReadRam
dispatch (Rehearse (ReadBulk address size)) = either P.reject pure (mkBulkWindow address size) >>= rehearseReadBulk
dispatch (Rehearse (RamAlloc size)) = rehearseRamAlloc size
dispatch (Rehearse (RamPush state manifest)) = do
  allocation <- readRamAllocState state
  plan <- readRamPushManifest manifest
  rehearseRamPush allocation plan
dispatch (Rehearse (RamFree path)) = readRamAllocState path >>= rehearseRamFree
dispatch (Rehearse (RamUnload path)) = readRamPushState path >>= rehearseRamUnload
dispatch (Rehearse (RamRelink _)) = P.reject "ram-relink has no rehearsal"
dispatch (Rehearse (PressKey key hold)) = rehearseKeyPress key hold
dispatch (DebugFlag step requested) = debugFlag step requested
dispatch (RamSession kind policy payload requested) = ramSession kind policy payload requested
dispatch (RehearseTask1 path) = do
  freeze <- readFrozenTask1 path
  relinker <- runfilesRelinker task1Payload
  validateTask1Reference relinker freeze
  putStrLn "task1-attempt: exact offline link verified; no device I/O and identifier not consumed"
dispatch (Live operation requested) = case operation of
  Identify -> withOutput operation requested $ \directory -> do
    ProductModel model <- runIdentify realClock nativeApi directory
    pure ("identify: "++model)
  ReadConfig path -> do
    -- The plan is parsed and validated before the output directory exists.
    plan <- readPlanFile path
    withOutput operation requested $ \directory -> do
      windows <- runRead realClock nativeApi plan directory
      pure ("read-config: "++show windows++" windows")
  EndSetting -> withOutput operation requested $ \directory -> do
    outcome <- runEndSetting realClock nativeApi directory
    pure ("end-setting: "++outcomeName outcome)
  ProbeRam -> withOutput operation requested $ \directory -> do
    probes <- runProbe realClock nativeApi directory
    pure ("probe-ram: "++show probes++" windows")
  ReadLog -> withOutput operation requested $ \directory -> do
    windows <- runReadLog realClock nativeApi directory
    pure ("read-log: "++show windows++" windows")
  ProbeBootRom -> withOutput operation requested $ \directory -> do
    windows <- runProbeBootRom realClock nativeApi directory
    pure ("probe-bootrom: "++show windows++" windows")
  ProbeArea2 -> withOutput operation requested $ \directory -> do
    windows <- runProbeArea2 realClock nativeApi directory
    pure ("probe-area2: "++show windows++" windows")
  ProbeStraps -> withOutput operation requested $ \directory -> do
    bytes <- runProbeStraps realClock nativeApi directory
    pure ("probe-straps: "++show bytes++" bytes")
  ProbeCode -> withOutput operation requested $ \directory -> do
    windows <- runProbeCode realClock nativeApi directory
    pure ("probe-code: "++show windows++" windows")
  ProbeOwnership -> withOutput operation requested $ \directory -> do
    windows <- runProbeOwnership realClock nativeApi directory
    pure ("probe-ownership: "++show windows++" windows")
  ProbeRoutes source -> do
    -- The derived plan is parsed and validated before the output directory exists.
    windows <- case source of
      RoutesFixed -> pure routeFixedWindows
      RoutesDerived path -> readRoutePlanFile path
    withOutput operation requested $ \directory -> do
      requests <- runProbeRoutes realClock nativeApi directory windows
      pure ("probe-routes: "++show requests++" read requests")
  DumpRam segment -> withOutput operation requested $ \directory -> do
    requests <- runDumpRam segment realClock nativeApi directory
    pure ("dump-ram "++segmentName segment++": "++show requests++" requests")
  ReadMedia -> withOutput operation requested $ \directory -> do
    bytes <- runReadMedia realClock nativeApi directory
    pure ("read-media: "++show bytes++" bytes")
  ArmAutoAct mode -> withOutput operation requested $ \directory -> do
    report <- runArmAutoAct mode realClock nativeApi directory
    pure ("arm-auto-act: "++armReportLine report)
  CommitF7 direction path -> do
    -- The reference is read and validated before the output directory exists.
    reference <- readReferenceWindow path
    putStrLn ("reference: "++path++" sha256="++referenceDigest reference)
    withOutput operation requested $ \directory -> do
      outcome <- runCommitF7 direction reference realClock nativeApi directory
      let line = directionName direction++": "++commitOutcomeLine direction outcome
      case outcome of
        Committed _ -> pure line
        _ -> P.reject line
  ReadRam path pacing -> do
    -- The plan and pacing are validated before the output directory exists.
    watch <- ramWatch path pacing
    withOutput operation requested $ \directory -> do
      requests <- runReadRam watch realClock nativeApi directory
      pure ("read-ram: "++show requests++" read requests;passes="++show (pacingPasses (watchPacing watch))
            ++";no write sent")
  WatchRam path seconds -> do
    watch <- wordWatch path seconds
    withOutput operation requested $ \directory ->
      watchRamResultLine <$> runWatchRam watch (putStrLn "WATCHING" >> hFlush stdout) realClock nativeApi directory
  ProbeSdHost pacing -> do
    watch <- sdHostPacedWatch pacing
    withOutput operation requested $ \directory -> do
      requests <- runReadRam watch realClock nativeApi directory
      pure ("probe-sd-host: "++show requests++" read requests;passes="++show (pacingPasses (watchPacing watch))
            ++";no write sent, so the session needs no supply cut")
  ReadBulk address size -> do
    -- The window is validated before the output directory exists.
    window <- either P.reject pure (mkBulkWindow address size)
    withOutput operation requested $ \directory ->
      readBulkResultLine <$> runReadBulk window realClock nativeApi directory
  RamAlloc size -> withOutput operation requested $ \directory -> do
    outcome <- runRamAlloc size realClock nativeApi directory
    case outcome of
      RamAllocated state -> pure ("ram-alloc: retained;state="++state++";relink before ram-push")
      RamAllocRefused reason -> P.reject ("ram-alloc refused: "++reason)
      RamAllocUncertain reason -> P.reject ("ram-alloc uncertain: "++reason++";send nothing further and power off")
  RamRelink path -> do
    allocation <- readRetainedAllocation path
    refuseUnpinnedKindLive (allocSize (retainedAllocation allocation))
    withOutput operation requested $ \directory -> do
      manifest <- runRamRelink (contractFor (allocSize (retainedAllocation allocation))) allocation directory
      pure ("ram-relink: manifest="++manifest)
  RamPush statePath manifestPath -> do
    allocation <- readRetainedAllocation statePath
    manifest <- readRamPushManifest manifestPath
    refuseUnpinnedKindLive (allocSize (retainedAllocation allocation))
    withOutput operation requested $ \directory -> do
      runRamPush (contractFor (allocSize (retainedAllocation allocation))) allocation manifest realClock nativeApi directory >>= ramPushLine
  RamFree path -> do
    allocation <- readRetainedAllocation path
    withOutput operation requested $ \directory -> do
      outcome <- runRamFree allocation realClock nativeApi directory
      case outcome of
        RamFreed -> pure "ram-free: allocation freed"
        RamFreeRefused reason -> P.reject ("ram-free refused: "++reason)
        RamFreeUncertain reason -> P.reject ("ram-free uncertain: "++reason++";send nothing further and power off")
  RamUnload path -> do
    state <- readRamPushState path
    refuseUnpinnedKindLive (stateSize state)
    when (fmap payloadKind (payloadOfSize (stateSize state)) == Just UsbToggle)
      (P.reject "ram-unload refused: USB toggle requires full battery removal; a suspended stub frame cannot be rolled back in place")
    withOutput operation requested $ \directory -> do
      outcome <- runRamUnload (contractFor (stateSize state)) state realClock nativeApi directory
      case outcome of
        RamUnloaded -> pure "ram-unload: rollback verified; allocation retained; full power removal and stock recovery checks required"
        RamUnloadRefused reason -> P.reject ("ram-unload refused: "++reason)
        RamUnloadUncertain reason -> P.reject ("ram-unload uncertain: "++reason++";send nothing further and power off")
  PressKey key hold -> withOutput operation requested $ \directory -> do
    outcome <- runKeyPress key hold realClock nativeApi directory
    let line = keyPressResultLine key hold outcome
    case outcome of
      KeyPressed _ -> pure line
      _ -> P.reject line

-- | The compiled contract of the payload whose allocation has `size` bytes.
contractFor :: Int -> ReviewedContract
contractFor size = case payloadKind <$> payloadOfSize size of
  Just ClassicChrome -> reviewedCcContract
  Just ClassicChromeIcon -> reviewedCcIconContract
  Just UsbToggle -> reviewedToggleContract
  Just RecipeBankModal75 -> error "scoped modal-75 payload has no compiled reviewed contract"
  Just RecipeBankLifecycle -> error "lifecycle payload has no compiled reviewed contract"
  Just RecipeBankModalLifecycle -> error "modal lifecycle payload has no compiled reviewed contract"
  Just RecipeBankModal75MenuEngine -> error "menu engine payload has no compiled reviewed contract"
  _ -> reviewedContract

-- | Payload kinds without a live review record.
refuseUnpinnedKindLive :: Int -> IO ()
refuseUnpinnedKindLive size = case payloadKind <$> payloadOfSize size of
  Just RecipeBankModal75 -> P.reject "scoped modal-75 payload has no approved live reviewed contract; use the host-only --ram-push-modal-scoped --unreviewed-relink emulator path"
  Just RecipeBankLifecycle -> P.reject "lifecycle payload has no approved live reviewed contract; use the host-only --ram-push-lifecycle --unreviewed-relink emulator path"
  Just RecipeBankModalLifecycle -> P.reject "modal lifecycle payload has no approved live reviewed contract; use the host-only --ram-push-lifecycle --ram-push-modal-scoped --unreviewed-relink emulator path"
  Just RecipeBankModal75MenuEngine -> P.reject "menu engine payload has no approved live reviewed contract; use the host-only --ram-push-modal-scoped --menu-engine-owned --unreviewed-relink emulator path"
  Just AfRing -> P.reject "AF ring has no approved live reviewed contract; use the host-only AF ring harness"
  Just Experiment -> P.reject "experiments relink and push only through ram-session experiment NAME, and come out by removing the battery"
  _ -> pure ()

-- | The kept at-rest capture of config window 0x000000 that debug-flag enable
-- and disable pass to commit-f7 as REFERENCE_BIN.
referencePath :: FilePath -> FilePath
referencePath workspace = workspace </> "private-data" </> "debug-flag" </> "reference-000000.bin"

debugFlag :: DebugFlagStep -> Maybe FilePath -> IO ()
debugFlag step requested = do
  workspace <- workspaceRoot
  let reference = referencePath workspace
  case step of
    FlagStatus -> do
      window <- readFixedPlan workspace Plan.GateByte "debug-flag-status"
      putStrLn ("debug-flag: "++gateBytes window)
    FlagBackup -> do
      window <- readFixedPlan workspace Plan.Adjustment42000 "debug-flag-backup"
      putStrLn ("debug-flag: "++gateBytes window)
      kept <- doesPathExist reference
      if kept
        then do
          old <- privateRegular "reference" reference 256
          let differing = [offset | (offset,a,b) <- zip3 [0 :: Int ..] (B.unpack old) (B.unpack window), a /= b, offset `notElem` [0x80,0x81,0xf7]]
          unless (B.length old == 256 && null differing) $
            P.reject ("window 0x000000 differs from the kept reference "++reference++" outside 0x80, 0x81 and 0xf7 at "
              ++unwords (map (\offset -> "0x"++showHex offset "") differing)++"; the reference was not replaced")
          putStrLn ("debug-flag: window 0x000000 matches the kept reference "++reference++" outside 0x80, 0x81 and 0xf7")
        else do
          ensurePrivateDirectory (takeDirectory reference)
          writePrivateBytes reference window
          putStrLn ("debug-flag: kept window 0x000000 as the reference "++reference)
    FlagEnable -> commit EnableStoredGate reference
    FlagDisable -> commit RestoreStoredGate reference
  where
    commit direction reference = do
      kept <- doesPathExist reference
      unless kept (P.reject ("no kept reference at "++reference++"; run debug-flag backup first"))
      dispatch (Live (CommitF7 direction reference) requested)
    readFixedPlan workspace scope name = do
      directory <- resolveNamed name requested
      plan <- fixedPlan workspace scope
      dispatch (Live (ReadConfig plan) (Just directory))
      window <- privateRegular "window" (directory </> "windows" </> "000000.bin") 256
      unless (B.length window == 256) (P.reject "config window 0x000000 is not 256 bytes")
      pure window

-- | The adjustment bytes the stored-gate route reads and the commit writes.
gateBytes :: B.ByteString -> String
gateBytes window = unwords [name++"="++hexByte (B.index window index) | (name,index) <- [("0xf7",0xf7),("0x80",0x80),("0x81",0x81),("0xa2",0xa2)]]
  ++ (if B.index window 0xf7 /= 0 then ";debug flag set" else ";debug flag clear")
  where hexByte value = let digits = showHex value "" in replicate (2-length digits) '0' ++ digits

-- | The fixed-range read plan of `scope` at private-data/read-plans/SCOPE.json,
-- generated there when absent.
fixedPlan :: FilePath -> Plan.Scope -> IO FilePath
fixedPlan workspace scope = do
  let directory = workspace </> "private-data" </> "read-plans"
      path = directory </> (Plan.scopeName scope++".json")
  present <- doesPathExist path
  unless present $ do
    name <- either P.reject pure (Plan.planId ("read-"++Plan.scopeName scope++"-v1"))
    generator <- sha256Of <$> (getExecutablePath >>= P.readBounded (256*1024*1024))
    plan <- either P.reject pure (Plan.buildPlan scope name generator [])
    document <- either P.reject pure (Plan.planValue plan)
    createDirectoryIfMissing True directory
    writePrivateBytes path (encodeCanonical document)
    putStrLn ("plan: "++path)
  pure path

ramPushLine :: RamPushOutcome -> IO String
ramPushLine outcome = case outcome of
  RamPushInstalled state -> pure ("ram-push: installed;state="++state++";exit requires full power removal and stock recovery checks")
  RamPushRefused reason -> P.reject ("ram-push refused: "++reason)
  RamPushUncertain reason -> P.reject ("ram-push uncertain: "++reason++";send nothing further and power off")

validateTask1Reference :: RamPushRelinker -> FrozenTask1 -> IO ()
validateTask1Reference relinker freeze =
  withRelinkedBuildUsing relinker EnforceAllowlist (frozenTask1Base freeze) $ \built ->
    verifyFrozenTask1 freeze (pinnedManifest built) >> pure ()

-- | One payload kind's alloc, relink and push in one session directory, after
-- a relink at the reference base that must match the compiled pins unless
-- they are waived.
ramSession :: String -> PinPolicy -> Payload -> Maybe FilePath -> IO ()
ramSession kind policy payload requested = do
  let size = payloadAllocationSize payload
      (referenceBase, _) = payloadReferenceBases payload
  workspace <- workspaceRoot
  createDirectoryIfMissing True (workspace </> payloadBuildRoot payload)
  relinker <- runfilesRelinker payload
  freeze <- case policy of
    FreezeTask1 path -> Just <$> readFrozenTask1 path
    _ -> pure Nothing
  case policy of
    RequirePins -> do
      withPinnedReviewedBuildUsing (contractFor size) relinker (Address referenceBase) (\_ -> pure ())
      putStrLn ("ram-session: "++kind++" relinks at 0x"++showHex referenceBase ""++" and matches the compiled pins")
    WaivePins -> do
      withRelinkedBuildUsing relinker EnforceAllowlist (Address referenceBase) $ \built -> do
        requireCompiledEntries (Address referenceBase) built
        noUnfrozenTask1 (pinnedManifest built)
      putStrLn ("ram-session: "++kind++" relinks at 0x"++showHex referenceBase ""++case payloadKind payload of
        Experiment -> "; experiments carry no pins"
        _ -> "; pins waived, so the build is not compared with the compiled source identity or publication contract")
    FreezeTask1 _ -> mapM_ (validateTask1Reference relinker) freeze
  root <- resolveNamed ("ram-session-"++kind) requested
  createOutput root
  let allocation = root </> "alloc"
      linked = root </> "link"
      pushed = root </> "push"
      state = allocation </> "ram-alloc-state.json"
      manifestPath = linked </> "ram-push-manifest.json"
      retainedNotice = hPutStrLn stderr ("ram-session: the allocation in "++state++" is retained and not installed;"++case freeze of
        Nothing -> " ram-free it or remove all power"
        Just _ -> " send nothing further and remove all power")
  mapM_ (consumeTask1Attempt (workspace </> "private-data" </> "body-b-task1-attempts")) freeze
  dispatch (Live (RamAlloc size) (Just allocation))
  case policy of
    RequirePins -> do
      dispatch (Live (RamRelink state) (Just linked)) `onException` retainedNotice
      (readRetainedAllocation state >> readRamPushManifest manifestPath >> pure ()) `onException` retainedNotice
      dispatch (Live (RamPush state manifestPath) (Just pushed))
    _ -> do
      (retained, manifest, observer) <- (do
        retained <- readRetainedAllocation state
        let base = allocBase (retainedAllocation retained)
        mapM_ (\expected -> unless (frozenTask1Base expected == base) (P.reject "Task1 allocation differs from the frozen base")) freeze
        createOutput linked
        withRelinkedBuildUsing relinker EnforceAllowlist base $ \built -> do
          requireCompiledEntries base built
          writePrivateBytes (linked </> "runtime.bin") (pinnedRuntime built)
          writePrivateBytes manifestPath (pinnedDocument built)
          let metadata = pinnedDirectory built </> "experiment.json"
          present <- doesFileExist metadata
          when present (B.readFile metadata >>= writePrivateBytes (linked </> "experiment.json"))
        putStrLn ("ram-relink: manifest="++manifestPath++case payloadKind payload of
          Experiment -> ";symbol addresses in "++(linked </> "experiment.json")
          _ -> ";pins waived")
        manifest <- readRamPushManifest manifestPath
        observer <- case freeze of
          Nothing -> noUnfrozenTask1 manifest >> pure NoRamPushObserver
          Just expected -> verifyFrozenTask1 expected manifest
        createOutput pushed
        pure (retained, manifest, observer)) `onException` retainedNotice
      putStrLn ("output: "++pushed)
      runRamPushWith xm1PeerCacheAvailability observer (retainedAllocation retained) manifest realClock nativeApi pushed >>= ramPushLine >>= putStrLn
  where
    noUnfrozenTask1 manifest = do
      bound <- payloadForManifest manifest
      when (task1PumpCallPayload bound) (P.reject "Task1 pump publication requires a frozen task1-attempt")
    requireCompiledEntries base built =
      unless (payloadKind payload == Experiment
        || manifestEntries (pinnedManifest built) == payloadEntries payload base)
        (P.reject "relinked installer entry offsets differ from the compiled installer layout")

ramWatch :: FilePath -> Maybe (Int,Int) -> IO RamWatch
ramWatch path pacing = do
  windows <- readRoutePlanFile path
  either P.reject pure (mkRamWatch windows =<< maybe (Right singlePass) (uncurry mkPacing) pacing)

wordWatch :: FilePath -> Int -> IO WordWatch
wordWatch path seconds = readRoutePlanFile path >>= \windows -> either P.reject pure (mkWordWatch windows seconds)

sdHostPacedWatch :: Maybe (Int,Int) -> IO RamWatch
sdHostPacedWatch pacing = either P.reject pure (sdHostWatch =<< maybe (Right singlePass) (uncurry mkPacing) pacing)

withOutput :: Operation -> Maybe FilePath -> (FilePath -> IO String) -> IO ()
withOutput operation requested action = do
  directory <- resolveOutput operation requested
  createOutput directory
  putStrLn ("output: "++directory)
  hFlush stdout
  action directory >>= putStrLn

resolveOutput :: Operation -> Maybe FilePath -> IO FilePath
resolveOutput operation = resolveNamed (operationName operation)

resolveNamed :: String -> Maybe FilePath -> IO FilePath
resolveNamed _ (Just directory) = do
  unless (isAbsolute directory) (P.reject "OUTDIR must be an absolute path")
  pure directory
resolveNamed name Nothing = do
  root <- workspaceRoot
  stamp <- formatTime defaultTimeLocale "%Y%m%dT%H%M%SZ" <$> getCurrentTime
  pure (root </> "private-data" </> "sessions" </> (stamp++"-"++name))

workspaceRoot :: IO FilePath
workspaceRoot = do
  workspace <- lookupEnv "BUILD_WORKSPACE_DIRECTORY"
  root <- maybe (P.reject "BUILD_WORKSPACE_DIRECTORY is unset; give OUTDIR or run with bazel run") pure workspace
  unless (isAbsolute root) (P.reject "BUILD_WORKSPACE_DIRECTORY must be an absolute path")
  pure root

createOutput :: FilePath -> IO ()
createOutput directory = do
  exists <- doesPathExist directory
  when exists (P.reject ("output directory already exists: "++directory))
  createDirectoryIfMissing True (takeDirectory directory)
  createDirectory directory
  -- The new directory inherits a possibly permissive umask; private mode is
  -- established before any journal line is written.
  setFileMode directory 0o700
  ensurePrivateDirectory directory
  bracket (openFd (takeDirectory directory) ReadOnly defaultFileFlags {directory=True,cloexec=True}) closeFd fileSynchronise
