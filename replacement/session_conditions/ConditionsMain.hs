-- | session-conditions plan TABLE OUT_PLAN
--   session-conditions check TABLE READ_RAM_DIR
--   session-conditions log-map plan OUT_PLAN
--   session-conditions log-map show READ_RAM_DIR
--   session-conditions log-map compare BEFORE_DIR AFTER_DIR
--
-- `plan` writes the stock pre-read's read-ram plan for the settings of TABLE (`conditions.json`).
-- `check` decodes every pass of a `camera read-ram` output directory taken with that plan, names each
-- refusal, and exits 0 only when no pass has one.
--
-- `log-map` reads the NAND block map of a one-pass capture taken with its own plan (`log-map-plan.json`). `compare`
-- exits 0 only when it shows no completed operation-log write.
module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.List (intercalate, isSuffixOf)
import Data.Word (Word32, Word8)
import Numeric (showHex)
import Replacement.LogMap
import Replacement.SessionConditions
import System.Directory (canonicalizePath, listDirectory)
import System.Environment (getArgs)
import System.Exit (exitFailure, exitWith, ExitCode (..))
import System.FilePath ((</>))
import System.IO (hPutStrLn, stderr)

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    ["plan", tablePath, out] -> readTable tablePath >>= BL.writeFile out . planJson
    ["check", tablePath, dir] -> do
      table <- readTable tablePath
      outcomes <- map (fmap (decodePass table)) <$> loadPasses table dir
      mapM_ report outcomes
      let met = all (null . refusals . snd) outcomes
      putStrLn ("session conditions: " ++ (if met then "MET" else "NOT MET") ++ " (" ++ show (length outcomes) ++ " pass(es))")
      unless (any (updateScreen . snd) outcomes) (putStrLn bootEndReminder)
      unless met (exitWith (ExitFailure 1))
    ["log-map", "plan", out] -> BL.writeFile out (windowsJson [mapWindow])
    ["log-map", "show", dir] -> readLogMap dir >>= mapM_ putStrLn . logMapLines
    ["log-map", "compare", beforeDir, afterDir] -> do
      paths <- mapM canonicalizePath [beforeDir, afterDir]
      case paths of
        [one, other] | one == other -> refuse "BEFORE and AFTER are the same capture"
        _ -> pure ()
      before <- readLogMap beforeDir
      after <- readLogMap afterDir
      putStrLn "before:" >> mapM_ putStrLn (logMapLines before)
      putStrLn "after:" >> mapM_ putStrLn (logMapLines after)
      let verdict = compareMaps before after
      putStrLn ("operation log: " ++ verdictText verdict)
      case verdict of
        NoCompletedWrite _ -> pure ()
        _ -> exitFailure
    _ -> refuse "usage: session-conditions plan TABLE OUT_PLAN | check TABLE READ_RAM_DIR | log-map (plan OUT_PLAN | show READ_RAM_DIR | compare BEFORE_DIR AFTER_DIR)"

refuse :: String -> IO a
refuse message = hPutStrLn stderr message >> exitFailure

-- | The one block map in a read-ram output directory.
readLogMap :: FilePath -> IO LogMap
readLogMap dir = do
  files <- listDirectory (dir </> "ram")
  case filter (drop 7 (captureName 0 (windowAddress mapWindow)) `isSuffixOf`) files of
    [file] -> B.readFile (dir </> "ram" </> file) >>= either (\problem -> refuse (dir ++ ": " ++ problem)) pure . parseLogMap
    found -> refuse (dir ++ ": " ++ show (length found) ++ " block-map captures, expected 1")

logMapLines :: LogMap -> [String]
logMapLines logMap =
  [ "  log blocks: " ++ intercalate ", " [blockName block ++ " " ++ maybe "unmapped" physicalText physical | (block, physical) <- logBlocks logMap]
  , "  free blocks: " ++ show (length (freeBlocks logMap))
  , "  a log write would land at: " ++ maybe "nowhere, fewer than four blocks are free"
      (\landing -> intercalate ", " [blockName block ++ " " ++ physicalText physical | (block, physical) <- landing]) (landingBlocks logMap) ]
  where
    physicalText physical = "0x" ++ showHex (0x380 + toInteger physical) ""
    blockName block = case block of
      Block5a -> "0x5a"
      Block5b -> "0x5b"
      Block5c -> "0x5c"
      Block5d -> "0x5d"

verdictText :: Verdict -> String
verdictText verdict = case verdict of
  NoCompletedWrite StillUnmapped -> "no completed write: its blocks were empty and still are (a write cut off by a supply cut could read the same)"
  NoCompletedWrite WouldHaveMoved -> "no completed write: its blocks are unchanged, and a write would have moved them"
  Written -> "written: its blocks were empty and now hold data"
  ErasedOrWritten -> "erased or written: its blocks changed"
  CannotTell LandsInPlace -> "cannot tell: its blocks are unchanged, but a write would have landed in the same places"
  CannotTell NoRoom -> "cannot tell: its blocks are unchanged, but fewer than four blocks were free"
  CannotTell FreeBlocksChanged -> "cannot tell: its blocks are unchanged, but other NAND blocks were taken or freed in between"

report :: (Int, Outcome) -> IO ()
report (n, outcome) = do
  putStrLn ("pass " ++ show n ++ ":")
  mapM_ profileLines (outcomeProfile outcome)
  mapM_ (putStrLn . overrideLine) (outcomeOverride outcome)
  putStrLn (operationLogLine outcome)
  mapM_ (putStrLn . lensLine outcome) (outcomeLens outcome)
  putStrLn (startupModeLine outcome)
  mapM_ (putStrLn . ("  REFUSED: " ++) . refusalText outcome) (refusals outcome)
  where
    profileLines profile = do
      putStrLn ("  selector 0x" ++ showHex (profileSelector profile) "" ++ " -> image " ++ show (profileImage profile))
      mapM_ settingLine (profileRows profile)
    settingLine row = do
      let s = rowSetting row
      putStrLn
        ( "  0x" ++ showHex (settingId s) "" ++ " " ++ settingName s ++ ": byte 0x" ++ showHex (settingByte s) "" ++ " = " ++ byteHex (rowByte row)
            ++ ", value " ++ show (rowValue row) ++ " = " ++ either id (\v -> valueName v ++ " (" ++ valueState v ++ ")") (rowName row)
            ++ (if settingConfirmed s then "" else " [mapping pending]")
            ++ "; required " ++ settingRequired s ++ ": " ++ (if rowMet row then "ok" else "FAIL")
            ++ " (other image value " ++ show (rowOther row) ++ ")\n    source: " ++ settingSource s )

byteHex :: Word8 -> String
byteHex b = "0x" ++ (if b < 16 then "0" else "") ++ showHex b ""

refusalText :: Outcome -> Refusal -> String
refusalText outcome refusal = case refusal of
  RefusedRead window fault -> "read 0x" ++ showHex (windowAddress window) "" ++ " " ++ faultText window fault ++ ": " ++ windowPurpose window
  RefusedSetting s -> "setting " ++ settingName s ++ " (0x" ++ showHex (settingId s) "" ++ ") is not shown " ++ settingRequired s
  RefusedOperationLog -> "operation log: " ++ operationLogText outcome
  RefusedLens -> "lens communication differs from the lens-absent baseline (state 1, no previous state 2, queue 0/0/0)"
  RefusedUpdateScreen -> "STOP NOW: the startup mode or the pending one reads 8, the firmware-update screen; remove the battery now"
  where
    faultText _ ReadMissing = "missing"
    faultText window (ReadLength count) = "has " ++ show count ++ " of " ++ show (windowLength window) ++ " bytes"

-- | A warning only.
overrideLine :: (Word32, Word32, Word32) -> String
overrideLine cells@(input, mode, skip) =
  "  WARNING (exit status unchanged): 30 s auto power-off override " ++ (if overrideArmed cells then "armed" else "disarmed")
    ++ " ([0x956b8c] = " ++ show input ++ ", [0x9500ec] = " ++ show mode ++ ", [0x96b465] = " ++ show skip
    ++ "; armed when 1, 3 and not 1; FUN_00d0bf78, x70view c44204c8c1 tu_00d0b9d0.c:206)"

operationLogLine :: Outcome -> String
operationLogLine outcome = "  operation log: " ++ operationLogText outcome
  ++ maybe "" (\value -> " (latch [0x4167780c] = " ++ show value ++ ")") (outcomeOperationLogLatch outcome)

operationLogText :: Outcome -> String
operationLogText outcome = case outcomeOperationLog outcome of
  Right item
    | operationLogClosed item -> "closed, item 0x266 = " ++ byteHex (operationLogItemByte item)
    | otherwise -> "item 0x266 = " ++ byteHex (operationLogItemByte item) ++ ", required 0x00; opens " ++ opened item
  Left ItemUnread -> "item 0x266 was not read"
  Left (BaseMoved base) -> "item 0x266 unknown, configuration base is 0x" ++ showHex base "" ++ ", expected 0x41acd800"
  where
    opened item = intercalate "; " (map pathText (operationLogOpens item) ++ unnamed (operationLogUnnamedBits item))
    unnamed 0 = []
    unnamed bits = ["no known path (unnamed bits " ++ byteHex bits ++ ")"]

pathText :: OperationLogPath -> String
pathText path = case path of
  FaultAndErrorEvent -> "fatal exception and internal-error event (bit 0)"
  SwitchOff -> "orderly switch-off (bit 2)"
  KeyCombination -> "S1 with DISP/BACK and UP held (bit 3)"

lensLine :: Outcome -> LensCommunication -> String
lensLine outcome lens =
  "  lens communication: " ++ (if lensAbsentBaseline lens then "lens-absent baseline" else "not the lens-absent baseline")
    ++ "; states " ++ show (lensState lens : lensPrevious lens) ++ " ([0x973760..0x97376c]), transfer queue " ++ show (lensQueue lens)
    ++ " ([0x9738b8..0x9738c0])"
    ++ maybe "" (\header -> ", last message 0x" ++ showHex header "" ++ " ([0x91a548]: opcode | sender << 16 | queue << 24)") (outcomeLensHeader outcome)

startupModeLine :: Outcome -> String
startupModeLine outcome = "  startup mode " ++ shown (outcomeStartupMode outcome) ++ " ([0x9500ec]), pending "
  ++ shown (outcomeStartupPending outcome) ++ " ([0x9500f8])"
  where shown = maybe "not read" show
