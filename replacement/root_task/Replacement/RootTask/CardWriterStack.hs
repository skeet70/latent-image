-- | What the photo writer leaves free of Task 28's stack, walked over the final image from the task's loop.
--
-- The walk is that of `private-data/scratch/Root1StepReview/stack-walk.py`: every branch counts as possible. Calls through
-- registers, recursion and Thumb are not followed.
module Replacement.RootTask.CardWriterStack
  ( Entry (..)
  , entries
  , deepest
  , refusals
  ) where

import Data.Bits (popCount, rotateR, shiftL, shiftR, testBit, (.&.))
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (wordAt)

-- | A place where stock's worker enters the photo writer.
data Entry = Entry
  { entryAt :: Word32
  , entryAbove :: Word32  -- ^ in use when the worker reaches it, counted from the loop
  } deriving (Eq, Show)

-- | Erase, open, close and seek. Stock's `0x711bc8`, order `0x2c25`, needs 2,776 bytes without our code and is not among them.
entries :: [Entry]
entries = [Entry 0x6ff84c 216, Entry 0x701634 304, Entry 0x701e18 720, Entry 0x6ff138 192]

-- | Stock's append open, `0x701638`, seeks the file it has just opened. Our seek writes for the handle of our open clip alone, so
-- this call goes on to stock's seek behind our 40 bytes and the six registers of stock's entry.
taken :: Word32 -> (Word32, Word32) -> (Word32, Word32)
taken 0x701638 (0x6ff138, used) = (0x6ff13c, used + 64)
taken _ call = call

-- | Task 28's stack, an interrupt's first entry on it, and the room to keep. An erase of 2026-12-31 leaves 504.
stackBytes, interruptEntry, room :: Word32
stackBytes = 0xc00
interruptEntry = 88
room = 496

-- | The kernel's entry that stock's services end in: it does not return to the stack it was called on.
stops :: S.Set Word32
stops = S.singleton 0xb28010

-- | The most a function has in use itself, and its calls with what is in use at each.
data Frame = Frame Word32 [(Word32, Word32)]

frame :: B.ByteString -> Word32 -> Frame
frame image start = go S.empty 0 [] [(start, 0)]
  where
    go _ most calls [] = Frame most (reverse calls)
    go seen most calls ((at, before) : rest)
      | at `S.member` seen || not (inside image at) || at /= start && before > 0 && word .&. 0xffff4800 == 0xe92d4800 = go seen most calls rest
      | otherwise = go (S.insert at seen) (max most used) (called ++ calls) ([(at + 4, used) | continues] ++ inner ++ rest)
      where
        word = wordAt image at
        always = word `shiftR` 28 == 14
        used = before + pushed word
        target = at + 8 + (if testBit word 23 then (word .&. 0xffffff) * 4 - 0x4000000 else (word .&. 0xffffff) * 4)
        isBranch = word `shiftR` 28 /= 15 && (word `shiftR` 25) .&. 7 == 5
        isCall = isBranch && testBit word 24
        -- Past the frame's end: a call in tail position.
        leaves = isBranch && not isCall && inside image target && target `S.notMember` seen && (target < start || target > start + 0x3000 || wordAt image target .&. 0xffff4000 == 0xe92d4000)
        returns = word .&. 0x0ffffff0 == 0x012fff10 || word .&. 0x0e508000 == 0x08108000
        loadsPc = (word `shiftR` 26) .&. 3 == 1 && testBit word 20 && word .&. 0xf000 == 0xf000
        called | isCall = [(target, used)]
               | leaves = [(target, 0)]
               | otherwise = []
        inner | isBranch && not isCall && not leaves = [(target, used)]
              | loadsPc && testBit word 25 && (word `shiftR` 16) .&. 15 /= 13 = [(to, used) | to <- reverse (jumpTable (at + if (word `shiftR` 16) .&. 15 == 15 then 8 else 4))]
              | otherwise = []
        continues = not (always && (isBranch && not isCall || returns || loadsPc))
    jumpTable first = takeWhile (\to -> to >= start && to < start + 0x4000 && to .&. 3 == 0) [wordAt image (first + 4 * index) | index <- [0 .. 63]]

pushed :: Word32 -> Word32
pushed word
  | word .&. 0x0fff0000 == 0x092d0000 = 4 * fromIntegral (popCount (word .&. 0xffff))
  | word .&. 0x0fff0fff == 0x052d0004 = 4
  | word .&. 0x0ffff000 == 0x024dd000 = (word .&. 255) `rotateR` fromIntegral (((word `shiftR` 8) .&. 15) `shiftL` 1)
  | word .&. 0x0fbf0f00 == 0x0d2d0b00 = 4 * (word .&. 255)
  | otherwise = 0

inside :: B.ByteString -> Word32 -> Bool
inside image at = at >= 0x40000 && at < min 0x1500000 (fromIntegral (B.length image) - 4)

-- | The deepest path from each address.
deepest :: B.ByteString -> [Word32] -> [Word32]
deepest image = snd . foldl' (\(known, found) at -> let (bytes, known') = walk S.empty known at in (known', found ++ [bytes])) (M.empty, [])
  where
    walk above known at
      | Just bytes <- M.lookup at known = (bytes, known)
      | at `S.member` above || at `S.member` stops || not (inside image at) = (0, known)
      | otherwise =
          let Frame most calls = frame image at
              (bytes, known') = foldl' (\(high, now) (to, used) -> let (below, next) = walk (S.insert at above) now to in (max high (used + below), next)) (most, known) (map (taken at) calls)
           in (bytes, M.insert at bytes known')

-- | Why the image may not run the photo writer.
refusals :: B.ByteString -> [String]
refusals image =
  [ "Task 28's stack at 0x" ++ showHex at (": " ++ show used ++ " and " ++ show interruptEntry ++ " bytes of " ++ show stackBytes ++ " leave less than " ++ show room)
  | (Entry at above, below) <- zip entries (deepest image (map entryAt entries)), let used = above + below, used + interruptEntry + room > stackBytes ]
