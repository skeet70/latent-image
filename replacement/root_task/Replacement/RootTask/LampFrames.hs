-- | The frames an image's witness sends besides the status stream, read from the image.
module Replacement.RootTask.LampFrames
  ( LampFrames (..)
  , lampFrames
  , terminalCode
  , terminalWords
  , guardTerminal
  , plainTerminal
  , hex8
  ) where

import Data.Bits (shiftL, testBit, (.|.))
import qualified Data.ByteString as B
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.HeldLoops (publishedTable)
import Replacement.RootTask.HelperCheck (Run (Check, MediaHook), runAddress)
import Replacement.RootTask.NandGuards (Change (..), jump, wordAt)

data LampFrames = LampFrames
  { terminalPc :: Word32  -- ^ the test terminal's second word
  , terminalLine :: Word32
  , terminalGuard :: Bool  -- ^ whether the terminal is a push on SYS mode's stack
  , helperCheck :: Bool  -- ^ whether the witness can send the runtime-helper check's frames
  , heldLoops :: Maybe Word32  -- ^ `publishedTable`
  } deriving (Eq, Show)

-- | The terminal is the witness bank's one `svc` with `mov r0, #15` (`Unit::Witness`) in the two words before it. Its line
-- is 2 when the block's flags arm core 1's step (`flag::CORE1_STEP`): the line of a step that ran. `guardTerminal` puts
-- `guardWords` in its place.
lampFrames :: B.ByteString -> Either String LampFrames
lampFrames boot = do
  check <- jump (runAddress MediaHook) (runAddress Check)
  loops <- publishedTable boot
  if B.length boot < 0xb26000 || wordAt boot block /= 0x314e5457 then Left "the image holds no witness block" else
    case [(at + 4, False) | at <- [bank + 8, bank + 12 .. 0xb25ffc], wordAt boot at == 0xef57544e, 0xe3a0000f `elem` [wordAt boot (at - 4), wordAt boot (at - 8)]]
      ++ [(at + 4, True) | at <- wordsAt guardWords boot] of
      [(pc, guard)] -> Right (LampFrames pc (if testBit (wordAt boot (block + 12)) 3 then 2 else 1) guard (wordAt boot (runAddress MediaHook) == check) loops)
      found -> Left ("the witness bank holds " ++ show (length found) ++ " test terminals, not 1")
  where block = 0xb20600

bank :: Word32
bank = 0xb25000

-- | `mov r0, #15; svc #0x57544e; b .`, the end of the terminal that stops with `Unit::Witness`.
plainWords :: [Word32]
plainWords = [0xe3a0000f, 0xef57544e, 0xeafffffe]

-- | `cps #0x1f; push {r0, r1}; svc #0x57544e`: a push that does not fault goes on to the panic, whose unit is then not 15.
guardWords :: [Word32]
guardWords = [0xf102001f, 0xe92d0003, 0xef57544e]

wordsAt :: [Word32] -> B.ByteString -> [Word32]
wordsAt words' boot = [at | at <- [bank, bank + 4 .. 0xb25ff4], and (zipWith (\place word -> wordAt boot place == word) [at, at + 4 ..] words')]

-- | The terminal as a push on SYS mode's stack, and as it was.
guardTerminal, plainTerminal :: B.ByteString -> Either String [Change]
guardTerminal = terminalFrom plainWords guardWords
plainTerminal = terminalFrom guardWords plainWords

terminalFrom :: [Word32] -> [Word32] -> B.ByteString -> Either String [Change]
terminalFrom old new boot = case wordsAt old boot of
  [at] -> Right (zipWith3 Change [at, at + 4 ..] old new)
  found -> Left ("the witness bank holds the terminal's old form " ++ show (length found) ++ " times, not once")

-- | The terminal's first word: class 2, the marker, unit 15 and the line; class 4 and the marker for `guardTerminal`. Its
-- low byte is the running task on the lamp.
terminalCode :: LampFrames -> Word32
terminalCode frames
  | terminalGuard frames = 4 `shiftL` 8 .|. 1 `shiftL` 11
  | otherwise = 2 `shiftL` 8 .|. 1 `shiftL` 11 .|. 15 `shiftL` 14 .|. terminalLine frames `shiftL` 19

-- | The words of its frame: an abort's also holds lr.
terminalWords :: LampFrames -> Int
terminalWords frames = if terminalGuard frames then 3 else 2

hex8 :: Word32 -> String
hex8 word = replicate (8 - length digits) '0' ++ digits
  where digits = showHex word ""
