-- | The last stage of a camera image: core 0 drives the known outputs idle before W2's first lamp store, and stops the shutter's
-- motors after 200 ms in a bounded wait (`replacement/witness/idle-park.S`).
module Replacement.RootTask.IdlePark (parents, idleParkChanges, Control (..), controlChanges) where

import Control.Monad (unless)
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), jump, wordAt)

-- | The frozen images this stage takes, by FFBOOT digest.
parents :: [(String, String)]
parents =
  [ ("PL1", "f09570cc0b95fb30da67d39f2717a69de520d8fa702b5d27f023d8a690319556")
  , ("APP1b", "c166f98e19fd421ff040910a135c3c2e89919287a5d79e682997bb816a5b0d54")
  , ("ROOT1 step 2", "90c96ab5891b5839f214e35df865117f1c57e1f6826a37f9005f61922cb1b4f1")
  , ("ROOT1 step 1", "f75023d29a7c273bfd5ec4396e6b5af6d6c24d2b08592fb0894fc55d61e2edf2")
  , ("MENU1", "48bd84988bb1d1bc5dcc73fd9353c9090c95b01978f853c624fea85cb49cf0d4")
  , ("APP1a", "00bfb7a69f18fd455db10752462599821562ce1b4ca194d49896d911cec44ef1")
  , ("RT1", "e7390c99262590292627bc2b25373cbea9c0b79506f209e5677ff36efcec3a79")
  , ("KD2", "dfb9656e4ba54a22d935e79cfd877f754d2db983969f1d0a16b8d3e5bdf731d0")
  ]

-- | `idle-park.ld`.
bank, bankSpace, faultTail, waitEntry :: Word32
bank = 0xb28600
bankSpace = 0x200
faultTail = 0xb28640
waitEntry = 0xb28690

-- | W2's call in the K-form bank, and the count's compare in the bounded waits' loop with the branch after it.
faultCall, waitCompare :: Word32
faultCall = 0xb25028
waitCompare = 0xb2806c

-- | The span taken and the changes for the linked `.idle` section. Refused: a parent whose bank is not clear or whose two
-- sites are not the witness's.
idleParkChanges :: B.ByteString -> B.ByteString -> Either String ([(Word32, Word32)], [Change])
idleParkChanges linked boot = do
  unless (B.length boot >= 0x1040000) (Left "the image is shorter than its witness")
  unless (B.length linked .&. 3 == 0 && at' waitEntry < B.length linked && B.length linked <= fromIntegral bankSpace - 4) (Left "the linked stores do not fit their bank")
  unless (B.all (== 0) (B.take (fromIntegral bankSpace) (B.drop (fromIntegral bank) boot))) (Left ("the bank at 0x" ++ showHex bank " is not clear"))
  let call = wordAt boot faultCall
      offset = call .&. 0xffffff
      w2 = faultCall + 8 + (if offset >= 0x800000 then offset - 0x1000000 else offset) `shiftL` 2
  unless (call `shiftR` 24 == 0xeb && w2 >= 0xb25000 && w2 < 0xb26000) (Left "the word at 0xb25028 is not the call of W2")
  unless (wordAt boot waitCompare == 0xe35c00c7 && wordAt boot (waitCompare + 4) == 0x1afffff0) (Left "the bounded waits' loop is not the one the stores return to")
  unless (wordAt linked (faultTail - bank) == 0xe7f000f0) (Left "the linked stores have no tail to write")
  toStores <- jump faultCall bank
  toWait <- jump waitCompare waitEntry
  toW2 <- jump faultTail w2
  let code = [ Change at 0 (if at == faultTail then toW2 else wordAt linked (fromIntegral offset'))
             | offset' <- [0, 4 .. B.length linked - 4], let at = bank + fromIntegral offset', wordAt linked (fromIntegral offset') /= 0 ]
  pure ([(bank, bank + bankSpace)], Change faultCall call (toStores .&. 0xffffff .|. 0xeb000000) : Change waitCompare 0xe35c00c7 toWait : code)
  where at' = fromIntegral . subtract bank

-- | What a control image forces at the start of live view, in the handler that ends a drive of the shutter while it still runs.
data Control
  = -- | An undefined instruction in motor A's timeout handler.
    MotorFault
  | -- | The same in drive B's.
    DriveFault
  | -- | An undefined instruction with motor A driven, and the first idle store goes to 0x1450000, which a no-access region covers.
    FirstStoreFault
  | -- | The same with the last idle store.
    LastStoreFault
  | -- | Once a boot, after motor A's start: core 0's next interrupt that finds the global lock free finds it held, under a tag
    -- of neither core. The bounded wait frees it after 50 wraps.
    MotorHeldLock
  deriving (Eq, Show)

-- | The changes to an image this stage made.
controlChanges :: Control -> B.ByteString -> Either String [Change]
controlChanges control boot = do
  unless (wordAt boot motorTimeout == 0xe92d4800 && wordAt boot waitCount == 0xe35c00c7 && wordAt boot faultTail `shiftR` 24 == 0xea)
    (Left "the image lacks the idle-level stores or the motor's handler")
  case control of
    MotorFault -> pure [Change motorTimeout 0xe92d4800 0xe7f000f0]
    DriveFault -> pure [Change driveTimeout (wordAt boot driveTimeout) 0xe7f000f0]
    FirstStoreFault -> storeFault firstStore 0xfff89040
    LastStoreFault -> storeFault lastStore 0xfff891cc
    MotorHeldLock -> do
      toArm <- jump motorStarted arm
      fromArm <- jump (arm + 4 * 7) (motorStarted + 4)
      toHold <- jump vectorLock hold
      fromHold <- jump (hold + 4 * 15) (vectorLock + 4)
      toFree <- jump waitCount free
      fromFree <- jump (free + 4 * 8) (waitCompare + 4)
      let words' =
            [ (arm, 0xe3001fc0), (arm + 4, 0xe34410b2) -- r1 = 0x40b20fc0, a word nothing uses
            , (arm + 8, 0xe5910000) -- ldr r0, [r1]
            , (arm + 12, 0xe3500000) -- cmp r0, #0
            , (arm + 16, 0x03a00001) -- moveq r0, #1
            , (arm + 20, 0x05810000) -- streq r0, [r1]
            , (arm + 24, 0xe3a00001) -- mov r0, #1
            , (arm + 28, fromArm)
            , (hold, 0xe3000804), (hold + 4, 0xe344000c) -- r0 = 0x400c0804, the global lock
            , (hold + 8, 0xe3001fc0), (hold + 12, 0xe34410b2)
            , (hold + 16, 0xe5912000) -- ldr r2, [r1]
            , (hold + 20, 0xe3520001) -- cmp r2, #1
            , (hold + 24, 0x1a000007) -- bne to the branch back
            , (hold + 28, 0xe5902000) -- ldr r2, [r0]
            , (hold + 32, 0xe3520000) -- cmp r2, #0
            , (hold + 36, 0x1a000004) -- bne to the branch back
            , (hold + 40, 0xe3a02002) -- mov r2, #2
            , (hold + 44, 0xe5812000) -- str r2, [r1]
            , (hold + 48, 0xe3a02013) -- mov r2, #0x13
            , (hold + 52, 0xe5802000) -- str r2, [r0]
            , (hold + 56, 0xf57ff04f) -- dsb
            , (hold + 60, fromHold)
            , (free, 0xe35c0032) -- cmp r12, #50
            , (free + 4, 0x1a000004) -- bne to the compare
            , (free + 8, 0xe590c000) -- ldr r12, [r0]
            , (free + 12, 0xe35c0013) -- cmp r12, #0x13
            , (free + 16, 0x03a0c000) -- moveq r12, #0
            , (free + 20, 0x0580c000) -- streq r12, [r0]
            , (free + 24, 0xe3a0c032) -- mov r12, #50
            , (free + 28, 0xe35c00c7) -- cmp r12, #199
            , (free + 32, fromFree) ]
      unless (all ((== 0) . wordAt boot . fst) words') (Left "the control's code is not in clear space")
      unless (wordAt boot motorStarted == 0xe3a00001 && wordAt boot vectorLock == 0xe59f01bc) (Left "the motor's start or core 0's vector is elsewhere")
      pure (Change motorStarted 0xe3a00001 toArm : Change vectorLock 0xe59f01bc toHold : Change waitCount 0xe35c00c7 toFree : [Change at 0 word | (at, word) <- words'])
  where
    storeFault at pad = do
      unless (wordAt boot at == pad) (Left "the idle stores' table is elsewhere")
      toDeny <- jump motorTimeout arm
      setRegion <- jump (arm + 4 * 5) 0x61c700
      let words' =
            [ 0xe3a00007 -- mov r0, #7: the region, off once the plain image is loaded
            , 0xe3001000, 0xe3401145 -- r1 = 0x1450000
            , 0xe3a0200b -- mov r2, #11: 4 KiB
            , 0xe3a03000 -- mov r3, #0
            , setRegion .&. 0xffffff .|. 0xeb000000 -- bl to stock's region setter, no access
            , 0xf57ff04f, 0xf57ff06f -- dsb; isb
            , 0xe7f000f0 ] -- udf #0
          placed = zip [arm, arm + 4 ..] words'
      unless (all ((== 0) . wordAt boot . fst) placed) (Left "the control's code is not in clear space")
      pure (Change motorTimeout 0xe92d4800 toDeny : Change at pad 0x01450000 : [Change place 0 word | (place, word) <- placed])
    firstStore = 0xb28644
    lastStore = firstStore + 8 * 8
    motorTimeout = 0xff3b3c
    driveTimeout = 0xff38c0
    waitCount = 0xb286c8
    motorStarted = 0xff39f4
    vectorLock = 0x40258
    arm = 0xb28700
    hold = 0xb28720
    free = 0xb28760
