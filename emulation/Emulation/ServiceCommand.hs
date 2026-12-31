{-# LANGUAGE OverloadedStrings #-}

-- | Stock service commands over the emulated camera's own USB service, for commands an owned image refuses.
module Emulation.ServiceCommand (runServiceCommands) where

import Control.Exception (finally)
import Control.Monad (forM, replicateM)
import Data.Aeson (Value, object, (.=))
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Word (Word32, Word8)
import Emulation.BridgeClient (Bridge, exchangeLine, readMemory, require)
import EmulatorUsb (bridgeUsbApi, emulatedClock)
import qualified FujiAF.Broker as P
import FujiAF.StoredGate (openReplyTail)
import FujiAF.Transport

-- | Writes each command byte to configuration index 0x80, which stock's application task takes as a command, and reads
-- the configuration window until the task has had time to answer. @watched@ is guest memory shown before and after.
runServiceCommands :: IO () -> Bridge -> FilePath -> (Word32, Int) -> [Word8] -> IO [Value]
runServiceCommands afterTransfer bridge directory (address, count) commands = do
  ensurePrivateDirectory directory
  clock <- emulatedClock
  let api = bridgeUsbApi (\line -> exchangeLine bridge line <* afterTransfer)
  session <- newSession clock api directory (1024 * 1024) 600000
  held <- newHeld
  flip finally (releaseHeld held api (\_ action -> action transferTimeoutMs)) $ do
    device <- acquireDevice session held
    let input = inputEndpoint (descriptors device)
        output = outputEndpoint (descriptors device)
        control opcode size sid = tx session (P.controlTransfer (P.control opcode size sid)) 12
    _ <- control 0xc0 8 0
    opened <- tx session (P.BulkIn input 8) 8
    require (drop 2 opened == openReplyTail) "the service did not open"
    let sid = sum (zipWith (*) [1, 256] (map fromIntegral opened))
        exchange frame = do
          _ <- control 0xd0 (length frame) sid
          _ <- tx session (P.BulkOut output frame) (length frame)
          _ <- control 0xd1 replyBytes sid
          tx session (P.BulkIn input replyBytes) replyBytes
        configuration = take 16 . drop (0x24 + 0x80) <$> exchange (wordsLE [0x1a0002, 0, 0, 0, 2, 1, 0, 0, 256])
        close = control 0xc4 2 sid >> tx session (P.BulkIn input 2) 2 >> pure ()
    flip finally close $ forM commands $ \code -> do
      before <- readMemory bridge (fromIntegral address) count
      reply <- exchange (wordsLE [0x1a0002, 0, 0, 0, 3, 1, 0, 0x80, 1] ++ [code])
      windows <- replicateM 16 configuration
      after <- readMemory bridge (fromIntegral address) count
      pure (object
        [ "command" .= code, "reply" .= P.hexBytes (take 0x24 reply), "configuration_0x80" .= map P.hexBytes [w | (index, w) <- zip [0 :: Int ..] windows, index `elem` [0, 15]]
        , "watched_before" .= P.hexBytes (B.unpack before), "watched_after" .= P.hexBytes (B.unpack after) ])
  where
    replyBytes = 0x124
    wordsLE = concatMap (\value -> [fromIntegral ((value :: Word32) `shiftR` place) | place <- [0, 8, 16, 24]])
