{-# LANGUAGE OverloadedStrings #-}

-- | @watch-ram@ over the emulated camera's USB service while its power switch goes to OFF.
module Emulation.SwitchWatch (SwitchWatch (..), runSwitchWatch) where

import Data.Aeson (Value, object, (.=))
import Data.Aeson.Types (parseEither, parseJSON)
import Data.IORef (newIORef, readIORef, writeIORef)
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import Data.Word (Word64)
import Emulation.BridgeClient (Bridge, call, command, exchangeLine, harness)
import EmulatorUsb (bridgeUsbApi)
import FujiAF.PlanDocument (readRoutePlanFile)
import FujiAF.Transport (Clock (..), ensurePrivateDirectory)
import FujiAF.WatchRam (WatchEnd (..), WatchResult (..), mkWordWatch, runWatchRam)

data SwitchWatch = SwitchWatch { switchWatchPlan :: FilePath, switchWatchSeconds :: Int }

-- | Reads the plan's words round after round for the given seconds of board time, and switches POWER OFF after the first
-- round. The times in @rounds.v1@ are board time in ns.
runSwitchWatch :: Bridge -> FilePath -> SwitchWatch -> IO Value
runSwitchWatch bridge directory (SwitchWatch plan seconds) = do
  windows <- readRoutePlanFile plan
  watch <- either harness pure (mkWordWatch windows seconds)
  ensurePrivateDirectory directory
  switched <- newIORef Nothing
  let boardClock = call bridge (command "board-clock" [])
      nanoseconds tick = tick * 250 `div` 3
      clock = TimedClock (nanoseconds <$> (boardClock >>= word "tick"))
        (\ms -> () <$ call bridge (command "idle-ticks" ["ticks" .= (ms * 12000)]))
      switchOff = call bridge (command "switch-off" []) >>= word "tick" >>= writeIORef switched . Just
  result <- runWatchRam watch switchOff clock (bridgeUsbApi (exchangeLine bridge)) directory
  end <- boardClock
  endTick <- word "tick" end
  at <- readIORef switched
  let ending = case watchEnd result of
        TimeUp -> ("time-up" :: String, Nothing)
        ReadFailed reason -> ("read-failed", Just reason)
        CallOutstanding reason -> ("call-outstanding", Just reason)
  pure (object
    [ "rounds" .= watchRounds result, "end" .= fst ending, "reason" .= snd ending, "cleanup_failed" .= watchCleanup result
    , "switched_tick" .= at, "switched_ns" .= fmap nanoseconds at, "end_tick" .= endTick, "end_ns" .= nanoseconds endTick
    , "supply_ended" .= KM.lookup "supply_ended" end, "stopped" .= KM.lookup "stopped" end ])
  where
    word name fields = maybe (harness ("the bridge's reply lacks " ++ K.toString name)) (either harness pure . parseEither parseJSON)
      (KM.lookup name fields) :: IO Word64
