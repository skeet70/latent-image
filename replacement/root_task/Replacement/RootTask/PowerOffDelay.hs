-- | The power switch leads to off on every supply. Stock's `0x633000` gives the seconds between sleep and off, 10 on an external
-- supply, and its two choosers take the sleep (`0x9500ec` = 12) for any value but 0.
module Replacement.RootTask.PowerOffDelay (powerOffDelayChanges) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), callsTo, wordAt)

entry :: Word32
entry = 0x633000

-- | The choosers of image 4 and image 5, and the sleep's own start.
callers :: [Word32]
callers = [0x6332ec, 0xd354ec, 0xd0ad14]

-- | The entry returns 0. Refused: a parent with another entry or a call site that no longer calls it.
powerOffDelayChanges :: B.ByteString -> Either String ([(Word32, Word32)], [Change])
powerOffDelayChanges boot = do
  forM_ callers $ \at -> unless (callsTo boot at entry) (Left ("0x" ++ showHex at " does not call 0x633000"))
  forM_ changes $ \(Change at old _) -> unless (wordAt boot at == old) (Left ("0x" ++ showHex at " is not stock's word"))
  pure ([], changes)
  where
    changes =
      [ Change entry 0xe92d4818 0xe3a00000 -- mov r0, #0
      , Change (entry + 4) 0xe28db00c 0xe12fff1e ] -- bx lr
