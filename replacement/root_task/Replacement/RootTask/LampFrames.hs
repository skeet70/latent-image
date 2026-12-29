-- | The frames an image's witness sends besides the status stream, read from the image.
module Replacement.RootTask.LampFrames
  ( LampFrames (..)
  , lampFrames
  , terminalCode
  , hex8
  ) where

import Data.Bits (shiftL, testBit, (.|.))
import qualified Data.ByteString as B
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.HeldLoops (publishedTable)
import Replacement.RootTask.HelperCheck (Run (Check, MediaHook), runAddress)
import Replacement.RootTask.NandGuards (jump, wordAt)

data LampFrames = LampFrames
  { terminalPc :: Word32  -- ^ the test terminal's second word
  , terminalLine :: Word32
  , helperCheck :: Bool  -- ^ whether the witness can send the runtime-helper check's frames
  , heldLoops :: Maybe Word32  -- ^ `publishedTable`
  } deriving (Eq, Show)

-- | The terminal is the witness bank's one `svc` with `mov r0, #15` (`Unit::Witness`) in the two words before it. Its line
-- is 2 when the block's flags arm core 1's step (`flag::CORE1_STEP`): the line of a step that ran.
lampFrames :: B.ByteString -> Either String LampFrames
lampFrames boot = do
  check <- jump (runAddress MediaHook) (runAddress Check)
  loops <- publishedTable boot
  if B.length boot < 0xb26000 || wordAt boot block /= 0x314e5457 then Left "the image holds no witness block" else
    case [at + 4 | at <- [bank + 8, bank + 12 .. 0xb25ffc], wordAt boot at == 0xef57544e, 0xe3a0000f `elem` [wordAt boot (at - 4), wordAt boot (at - 8)]] of
      [pc] -> Right (LampFrames pc (if testBit (wordAt boot (block + 12)) 3 then 2 else 1) (wordAt boot (runAddress MediaHook) == check) loops)
      found -> Left ("the witness bank holds " ++ show (length found) ++ " test terminals, not 1")
  where
    bank = 0xb25000
    block = 0xb20600

-- | The terminal's first word: class 2, the marker, unit 15 and the line. Its low byte is the running task on the lamp.
terminalCode :: LampFrames -> Word32
terminalCode frames = 2 `shiftL` 8 .|. 1 `shiftL` 11 .|. 15 `shiftL` 14 .|. terminalLine frames `shiftL` 19

hex8 :: Word32 -> String
hex8 word = replicate (8 - length digits) '0' ++ digits
  where digits = showHex word ""
