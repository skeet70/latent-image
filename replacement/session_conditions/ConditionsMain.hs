-- | session-conditions plan TABLE OUT_PLAN
--   session-conditions check TABLE READ_RAM_DIR
--
-- `plan` writes the stock pre-read's read-ram plan for the settings of TABLE (`conditions.json`):
-- the profile image selector and each image's span over the settings' bytes. `check` decodes every
-- pass of a `camera read-ram` output directory taken with that plan, prints each setting's byte,
-- value, name and on/off in the active image (the other image's value alongside), and exits 0 only
-- when every pass shows every setting at its required state under a confirmed mapping and
-- configuration item 0x266 as 0x00.
module Main (main) where

import qualified Data.ByteString.Lazy as BL
import Data.List (intercalate)
import Data.Word (Word8)
import Numeric (showHex)
import Replacement.SessionConditions
import System.Environment (getArgs)
import System.Exit (exitFailure, exitWith, ExitCode (..))
import System.IO (hPutStrLn, stderr)

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    ["plan", tablePath, out] -> readTable tablePath >>= BL.writeFile out . planJson
    ["check", tablePath, dir] -> do
      table <- readTable tablePath
      passes <- loadPasses table dir
      results <- mapM (report table) passes
      let met = and results
      putStrLn ("session-1 conditions: " ++ (if met then "MET" else "NOT MET") ++ " (" ++ show (length passes) ++ " pass(es))")
      putStrLn bootEndReminder
      if met then pure () else exitWith (ExitFailure 1)
    _ -> hPutStrLn stderr "usage: session-conditions plan TABLE OUT_PLAN | check TABLE READ_RAM_DIR" >> exitFailure

report :: Table -> (Int, Pass) -> IO Bool
report table (n, pass) = do
  let outcome = decodePass table pass
  putStrLn ("pass " ++ show n ++ ": selector 0x" ++ showHex (outcomeSelector outcome) "" ++ " -> image " ++ show (outcomeImage outcome))
  mapM_ row (outcomeRows outcome)
  putStrLn (overrideLine outcome)
  putStrLn (operationLogLine outcome)
  pure (passMet outcome)
  where
    row (s, b, value, other, named, ok) =
      putStrLn
        ( "  0x" ++ showHex (settingId s) "" ++ " " ++ settingName s ++ ": byte 0x" ++ showHex (settingByte s) "" ++ " = " ++ byteHex b
            ++ ", value " ++ show value ++ " = " ++ either id (\v -> valueName v ++ " (" ++ valueState v ++ ")") named
            ++ (if settingConfirmed s then "" else " [mapping pending]")
            ++ "; required " ++ settingRequired s ++ ": " ++ (if ok then "ok" else "FAIL")
            ++ " (other image value " ++ show other ++ ")\n    source: " ++ settingSource s )

byteHex :: Word8 -> String
byteHex b = "0x" ++ (if b < 16 then "0" else "") ++ showHex b ""

-- | A warning only.
overrideLine :: Outcome -> String
overrideLine outcome =
  let (input, mode, skip) = outcomeOverride outcome
  in "  WARNING (exit status unchanged): 30 s auto power-off override " ++ (if overrideArmed outcome then "armed" else "disarmed")
       ++ " ([0x956b8c] = " ++ show input ++ ", [0x9500ec] = " ++ show mode ++ ", [0x96b465] = " ++ show skip
       ++ "; armed when 1, 3 and not 1; FUN_00d0bf78, x70view c44204c8c1 tu_00d0b9d0.c:206)"

operationLogLine :: Outcome -> String
operationLogLine outcome = "  operation log: " ++ verdict ++ latch
  where
    verdict = case outcomeOperationLog outcome of
      Right item
        | operationLogClosed item -> "closed, item 0x266 = " ++ byteHex (operationLogItemByte item)
        | otherwise -> "REFUSED, item 0x266 = " ++ byteHex (operationLogItemByte item) ++ ", required 0x00; opens " ++ opened item
      Left ReadMissing -> "REFUSED, item 0x266 was not read"
      Left (ReadLength address count) -> "REFUSED, item 0x266 unknown: " ++ show count ++ " bytes read at 0x" ++ showHex address ""
      Left (BaseMoved base) -> "REFUSED, item 0x266 unknown: configuration base is 0x" ++ showHex base "" ++ ", expected 0x41acd800"
    latch = maybe "" (\value -> " (latch [0x4167780c] = " ++ show value ++ ")") (outcomeOperationLogLatch outcome)
    opened item = intercalate "; " (map pathText (operationLogOpens item) ++ unnamed (operationLogUnnamedBits item))
    unnamed 0 = []
    unnamed bits = ["no known path (unnamed bits " ++ byteHex bits ++ ")"]

pathText :: OperationLogPath -> String
pathText path = case path of
  FaultAndErrorEvent -> "fatal exception and internal-error event (bit 0)"
  SwitchOff -> "orderly switch-off (bit 2)"
  KeyCombination -> "S1 with DISP/BACK and UP held (bit 3)"
