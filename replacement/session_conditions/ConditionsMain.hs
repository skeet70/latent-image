-- | session-conditions plan TABLE OUT_PLAN
--   session-conditions check TABLE READ_RAM_DIR
--
-- `plan` writes the stock pre-read's read-ram plan for the settings of TABLE (`conditions.json`):
-- the profile image selector and each image's span over the settings' bytes. `check` decodes every
-- pass of a `camera read-ram` output directory taken with that plan, prints each setting's byte,
-- value, name and on/off in the active image (the other image's value alongside), and exits 0 only
-- when every pass shows every setting at its required state under a confirmed mapping.
module Main (main) where

import qualified Data.ByteString.Lazy as BL
import Data.Word (Word8)
import Data.Bits (shiftR, (.&.))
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
  putStrLn (faultLogLine outcome)
  putStrLn (lensComLine outcome)
  putStrLn (startupModeLine outcome)
  pure (passMet outcome && not (updateScreen outcome))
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

-- | A warning only: the exit status follows the four settings.
overrideLine :: Outcome -> String
overrideLine outcome =
  let (input, mode, skip) = outcomeOverride outcome
  in "  WARNING (exit status unchanged): 30 s auto power-off override " ++ (if overrideArmed outcome then "armed" else "disarmed")
       ++ " ([0x956b8c] = " ++ show input ++ ", [0x9500ec] = " ++ show mode ++ ", [0x96b465] = " ++ show skip
       ++ "; armed when 1, 3 and not 1; FUN_00d0bf78, x70view c44204c8c1 tu_00d0b9d0.c:206)"

-- | Information only: the exit status follows the four settings.
faultLogLine :: Outcome -> String
faultLogLine outcome =
  let (base, bytes, latch) = outcomeFaultLog outcome
      raw = " ([0x96ca50] = 0x" ++ showHex base "" ++ ", item 0x266 = 0x" ++ showHex ((bytes `shiftR` 16) .&. 0xff) ""
        ++ ", latch [0x4167780c] = " ++ show latch ++ "; enabled when item bit 0 is set and the latch is 0)"
  in case faultLogEnabled outcome of
       Right enabled -> "  operation log on fault: " ++ (if enabled then "enabled" else "disabled") ++ raw
       Left moved -> "  operation log on fault: UNKNOWN, configuration base is 0x" ++ showHex moved "" ++ "; re-read 4 B at 0x"
         ++ showHex (moved + 0x264) "" ++ raw

-- | Information only (a warning when the link was open): the exit status follows the four settings.
lensComLine :: Outcome -> String
lensComLine outcome =
  let (states, header, transfer) = outcomeLensCom outcome
      raw = "states " ++ show states ++ " ([0x973760..0x97376c]), last message 0x" ++ showHex header ""
        ++ " ([0x91a548]: opcode | sender << 16 | queue << 24), transfer queue " ++ show transfer ++ " ([0x9738b8..0x9738c0])"
  in if lensLinkOpen outcome
       then "  WARNING (exit status unchanged): lens communication reached state 2, its link was open; " ++ raw
       else "  lens communication: link closed; " ++ raw

-- | A stop when either startup mode word reads 8 (the firmware-update screen): NOT MET.
startupModeLine :: Outcome -> String
startupModeLine outcome =
  let (_, mode, _) = outcomeOverride outcome
      raw = "mode " ++ show mode ++ " ([0x9500ec]), pending " ++ show (outcomeStartupPending outcome) ++ " ([0x9500f8])"
  in if updateScreen outcome
       then "  STOP NOW: the UI's startup mode reads 8, the firmware-update screen (a key was held at power-on); battery removal now; " ++ raw
       else "  startup mode: not the firmware-update screen; " ++ raw
