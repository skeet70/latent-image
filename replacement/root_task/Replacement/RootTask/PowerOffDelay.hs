-- | The power switch leads to off on every supply. Stock's two choosers ask `0x633000` for the seconds between sleep and off and
-- take off (`0x9500ec` = 13) only for 0; now they always do. A sleep by event 15 (`0xd356ac`) keeps stock's seconds.
module Replacement.RootTask.PowerOffDelay (powerOffDelayChanges) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), wordAt)

-- | Image 4's chooser, then image 5's: the `beq` to state 13 becomes `b`. Refused: a parent with another chooser.
powerOffDelayChanges :: B.ByteString -> Either String ([(Word32, Word32)], [Change])
powerOffDelayChanges boot = do
  forM_ (choosers <> [(at, old) | Change at old _ <- changes]) $ \(at, old) ->
    unless (wordAt boot at == old) (Left ("0x" ++ showHex at " is not stock's word"))
  pure ([], changes)
  where
    choosers =
      [ (0x6332ec, 0xebffff43), (0x6332f0, 0xe3500000) -- bl 0x633000; cmp r0, #0
      , (0xd354ec, 0xebe3f6c3), (0xd354f0, 0xe3500000) ]
    changes =
      [ Change 0x6332f4 0x0a00000b 0xea00000b
      , Change 0xd354f4 0x0a000018 0xea000018 ]
