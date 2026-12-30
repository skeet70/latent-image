-- | The memory instructions of each byte-copy routine an image can hold at 'copyStart'.
module Replacement.RuntimeHelpers.CopyRoutine
  ( CopyAccess (..)
  , CopyRoutine (..)
  , copyStart
  , copyLength
  , stockCopy
  , ownedCopy
  , copyRoutines
  , installedCopy
  , copySteps
  , decodedAccesses
  ) where

import Data.Bits (shiftL, shiftR, testBit, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (find)
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)

data CopyAccess = CopyAccess {accessPc :: Word32, accessWidth :: Int}
  deriving (Eq, Show)

data CopyBody = StockBody | OwnedBody
  deriving (Eq, Show)

data CopyRoutine = CopyRoutine
  { copyBody :: CopyBody
  , -- | SHA-256 of the 'copyLength' bytes at 'copyStart'.
    copyDigest :: String
  , -- | The instructions that save and restore registers on the stack.
    copyFrame :: [Word32]
  , copyLoads :: [CopyAccess]
  , copyStores :: [CopyAccess]
  }
  deriving (Eq, Show)

copyStart :: Word32
copyStart = 0x722054

copyLength :: Int
copyLength = 0x124

stockCopy, ownedCopy :: CopyRoutine
stockCopy = paired StockBody "fdd89402855fb6d349f227be3f77f6d84336f1dfd1ff5e4ffe5bb88e27d8187f" [0x722054, 0x722170]
  [(0x722080, 1), (0x7220c4, 4), (0x7220e8, 1), (0x722130, 2), (0x722150, 1), (0x72215c, 1)]
ownedCopy = paired OwnedBody "389d113a75fce2f444a66ae74ee11dfdb0aeff31039bad56e681849733454d4c" [0x722054, 0x722144]
  [ (0x72207c, 1), (0x7220c8, 4), (0x7220d0, 4), (0x7220d8, 4), (0x7220e0, 4), (0x7220f4, 4), (0x7220fc, 4), (0x722104, 4)
  , (0x722124, 1), (0x72213c, 1), (0x72214c, 2), (0x722164, 1) ]

-- | A routine whose every load is followed by the store of the same width.
paired :: CopyBody -> String -> [Word32] -> [(Word32, Int)] -> CopyRoutine
paired body digest frame loads =
  CopyRoutine body digest frame [CopyAccess pc width | (pc, width) <- loads] [CopyAccess (pc + 4) width | (pc, width) <- loads]

-- | The loads, each followed by its store, that a copy of @size@ bytes executes.
copySteps :: CopyRoutine -> Word32 -> Word32 -> Word32 -> [(CopyAccess, CopyAccess)]
copySteps routine to from size = [step | pc <- pcs, step <- zip (copyLoads routine) (copyStores routine), accessPc (fst step) == pc]
  where
    pcs = case copyBody routine of
      StockBody
        | large -> times prefix [0x722080] ++ times wholeWords [0x7220c4] ++ times tailBytes [0x7220e8]
        | even both -> times halfwords [0x722130] ++ times (size .&. 1) [0x722150]
        | otherwise -> times size [0x72215c]
      OwnedBody
        | large -> times prefix [0x72207c] ++ ownedWords (4 * wholeWords) ++ times tailBytes [0x722124]
        | odd both -> times size [0x722164]
        | both .&. 0xc0000003 == 0 && size >= 8 -> ownedWords (2 * halfwords) ++ times (halfwords .&. 1) [0x72214c] ++ times (size .&. 1) [0x72213c]
        | otherwise -> times halfwords [0x72214c] ++ times (size .&. 1) [0x72213c]
    both = to .|. from
    large = size > 1024 && (to - from) .&. 3 == 0
    prefix = 4 - to .&. 3
    (wholeWords, tailBytes) = (size - prefix) `divMod` 4
    halfwords = size `div` 2
    ownedWords bytes =
      times (bytes `div` 16) [0x7220c8, 0x7220d0, 0x7220d8, 0x7220e0]
        ++ times ((bytes `div` 8) .&. 1) [0x7220f4, 0x7220fc]
        ++ times ((bytes `div` 4) .&. 1) [0x722104]
    times count = concat . replicate (fromIntegral count)

copyRoutines :: [CopyRoutine]
copyRoutines = [stockCopy, ownedCopy]

-- | The declared routine whose code is these 'copyLength' bytes.
installedCopy :: B.ByteString -> Either String CopyRoutine
installedCopy bytes = maybe (Left "the installed byte copy is neither stock's nor the owned one") Right (find ((== digest) . copyDigest) copyRoutines)
  where
    digest = sha256Hex (sha256 bytes)

-- | The immediate-offset loads and stores in A32 code at 'copyStart', apart from those through sp.
decodedAccesses :: B.ByteString -> ([CopyAccess], [CopyAccess])
decodedAccesses bytes = (map snd (filter fst accesses), map snd (filter (not . fst) accesses))
  where
    accesses = [(testBit word 20, CopyAccess pc width) | (pc, word) <- zip [copyStart, copyStart + 4 ..] (codeWords bytes), Just width <- [accessed word], (word `shiftR` 16) .&. 15 /= 13]
    accessed word
      | word .&. 0x0e000000 == 0x04000000 = Just (if testBit word 22 then 1 else 4)
      | word .&. 0x0e4000f0 == 0x004000b0 = Just 2
      | otherwise = Nothing

codeWords :: B.ByteString -> [Word32]
codeWords bytes = case map fromIntegral (B.unpack (B.take 4 bytes)) of
  [a, b, c, d] -> (a .|. b `shiftL` 8 .|. c `shiftL` 16 .|. d `shiftL` 24) : codeWords (B.drop 4 bytes)
  _ -> []
