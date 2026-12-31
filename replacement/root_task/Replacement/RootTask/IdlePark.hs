-- | The last stage of a camera image: core 0 drives the known outputs idle before W2's first lamp store, and stops the shutter's
-- motors after 200 ms in a bounded wait (`replacement/witness/idle-park.S`).
module Replacement.RootTask.IdlePark (parents, bankShift, idleParkChanges, idleParkChanged, Control (..), controlChanges) where

import Control.Monad (unless)
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Maybe (isJust)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), jump, wordAt)

-- | The frozen images this stage takes, by FFBOOT digest.
parents :: [(String, String)]
parents =
  [ ("the drawing measurement", "6175b975b10d776db93b431336e0de5c4ad1a42cada0416b71ac9baccd0f5ad0")
  , ("KD3a", "f01163239fa440168b99df2b7bdaaa2c636275e0f69de3e787e9c759d173f942")
  , ("KD3b", "898e36454102e13240971775834d8f8479e3cb19a80a5754eed571e094bd7243")
  , ("PL2", "47013100e8bba90e8eeaec0d8e5b448a2ebcca16295467f591e5744aabb7656c")
  , ("FB1", "6057762334b686a2585510424615b101cf461f1ecb68cd2c2e547903b6085bd0")
  , ("PL1", "f09570cc0b95fb30da67d39f2717a69de520d8fa702b5d27f023d8a690319556")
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

-- | Core 1's fault call, which its own witness takes; the compare in that witness's wait loop with the branch after it; and
-- `idle-park-core1.ld`.
core1Fault, core1Compare, ownWait :: Word32
core1Fault = 0xd0cf4
core1Compare = 0xb2a0e0
ownWait = 0xb28780

-- | The span taken and the changes for the linked `.idle` section, and for `idle-park-core1`'s where core 1 has its own
-- witness. Refused: a parent whose bank is not clear, whose sites are not the witness's, or which needs the other set of runs.
idleParkChanges :: B.ByteString -> Maybe B.ByteString -> B.ByteString -> Either String ([(Word32, Word32)], [Change])
idleParkChanges linked core1 boot = do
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
  toCore1Witness <- jump core1Fault 0xb2a00c
  unless (isJust core1 == (wordAt boot core1Fault == toCore1Witness)) (Left "the runs for core 1's own witness belong exactly to an image with it")
  own <- case core1 of
    Nothing -> pure []
    Just run -> do
      unless (B.length run .&. 3 == 0 && B.length run <= 0x40 && at' ownWait >= B.length linked) (Left "the linked stop does not fit its place")
      unless (wordAt boot core1Compare == 0xe35c00c8 && wordAt boot (core1Compare + 4) == 0x1affffef) (Left "core 1's wait loop is not the one the stop returns to")
      toOwn <- jump core1Compare ownWait
      pure (Change core1Compare 0xe35c00c8 toOwn : [Change (ownWait + fromIntegral offset') 0 (wordAt run (fromIntegral offset')) | offset' <- [0, 4 .. B.length run - 4]])
  let code = [ Change at 0 (if at == faultTail then toW2 else wordAt linked (fromIntegral offset'))
             | offset' <- [0, 4 .. B.length linked - 4], let at = bank + fromIntegral offset', wordAt linked (fromIntegral offset') /= 0 ]
  pure ([(bank, bank + bankSpace)], Change faultCall call (toStores .&. 0xffffff .|. 0xeb000000) : Change waitCompare 0xe35c00c7 toWait : code ++ own)
  where at' = fromIntegral . subtract bank

-- | Where the bank lies in an image: 0, or its distance behind the fault path (`SwitchOff.hs`, `overIdleParkChanges`).
bankShift :: B.ByteString -> Word32
bankShift boot = if wordAt boot (0xb286c8 + 0xd300) == 0xe35c00c7 then 0xd300 else 0

-- | The words in which @image@ differs from @staged@, an image of this stage, with the word of each: in the bank, in the code
-- its hooks sit in and lead to, the fault path's among it, and at every branch from elsewhere into that code.
idleParkChanged :: B.ByteString -> B.ByteString -> Either String [(Word32, Word32, Word32)]
idleParkChanged staged image = do
  unless (B.length staged >= 0x1040000 && B.length image >= 0x1040000) (Left "an image is shorter than its witness")
  let shift = bankShift staged
  unless (target faultCall == Just bank && target waitCompare == Just (waitEntry + shift) && maybe False (inside w2Code) (target (faultTail + shift)))
    (Left "the staged image lacks this stage")
  own <- jump core1Fault 0xb2a00c
  let core1 = wordAt staged core1Fault == own
  unless (not core1 || target core1Compare == Just (if shift == 0 then ownWait else 0xb35828)) (Left "the staged image lacks the stop in core 1's wait loop")
  let code = [w2Code, (0xb28000, 0xb28800)] ++ [(0xb2a000, 0xb2b000) | core1] ++ (if shift == 0 then [] else [(0xb26800, 0xb27000), (0xb27800, 0xb28000), (0xb35800, 0xb35c00)])
      watched at = any (`inside` at) code || maybe False (\to -> any (`inside` to) code) (target at)
  pure [(at, wordAt staged at, wordAt image at) | at <- [0x40000, 0x40004 .. 0x103fffc], wordAt staged at /= wordAt image at, watched at]
  where
    w2Code = (0xb25000, 0xb26000)
    inside (low, high) at = low <= at && at < high
    target at
      | word `shiftR` 25 .&. 7 == 5 = Just (at + 8 + (if offset >= 0x800000 then offset - 0x1000000 else offset) `shiftL` 2)
      | otherwise = Nothing
      where word = wordAt staged at
            offset = word .&. 0xffffff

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
  | -- | The same with the fault path's shutter word armed when the lock is taken. Only behind the fault path.
    MotorHeldLockArmed
  | -- | The same with the word of the motors' reset.
    MotorHeldLockReset
  | -- | The same for a lock of domain B, a word of the control's own that core 0 acquires through domain B's `0xd398c` in that
    -- interrupt. Only in an image whose core 1 has its own witness.
    MotorHeldDomainB
  deriving (Eq, Show)

-- | The changes to an image this stage made.
controlChanges :: Control -> B.ByteString -> Either String [Change]
controlChanges control boot = do
  unless (wordAt boot motorTimeout == 0xe92d4800 && wordAt boot waitCount == 0xe35c00c7 && wordAt boot (faultTail + shift) `shiftR` 24 == 0xea)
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
            [ (arm, 0xe3001ee0), (arm + 4, 0xe34410b2) -- r1 = 0x40b20ee0, a word nothing uses
            , (arm + 8, 0xe5910000) -- ldr r0, [r1]
            , (arm + 12, 0xe3500000) -- cmp r0, #0
            , (arm + 16, 0x03a00001) -- moveq r0, #1
            , (arm + 20, 0x05810000) -- streq r0, [r1]
            , (arm + 24, 0xe3a00001) -- mov r0, #1
            , (arm + 28, fromArm)
            , (hold, 0xe3000804), (hold + 4, 0xe344000c) -- r0 = 0x400c0804, the global lock
            , (hold + 8, 0xe3001ee0), (hold + 12, 0xe34410b2)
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
      unless (all (clear . fst) words') (Left "the control's code is not in clear space")
      unless (wordAt boot motorStarted == 0xe3a00001 && wordAt boot vectorLock == 0xe59f01bc) (Left "the motor's start or core 0's vector is elsewhere")
      pure (Change motorStarted 0xe3a00001 toArm : Change vectorLock 0xe59f01bc toHold : Change waitCount 0xe35c00c7 toFree : [Change at (wordAt boot at) word | (at, word) <- words'])
    MotorHeldLockArmed -> heldArmed 0xe58120e0 -- str r2, [r1, #0xe0], the shutter's word
    MotorHeldLockReset -> heldArmed 0xe58120f0 -- str r2, [r1, #0xf0], the motors' reset's
    MotorHeldDomainB -> do
      toArm <- jump motorStarted arm
      fromArm <- jump (arm + 4 * 7) (motorStarted + 4)
      toHold <- jump vectorLock hold
      acquire <- jump (hold + 4 * 13) 0xd398c
      fromHold <- jump (hold + 4 * 16) (vectorLock + 4)
      toFree <- jump ownCount freeOwn
      fromFree <- jump (freeOwn + 4 * 8) (core1Compare + 4)
      let words' =
            zip [arm, arm + 4 ..]
              [ 0xe3001ee0, 0xe34410b2 -- r1 = 0x40b20ee0
              , 0xe5910000, 0xe3500000, 0x03a00001, 0x05810000 -- the flag 0 becomes 1
              , 0xe3a00001 -- mov r0, #1
              , fromArm ]
            ++ zip [hold, hold + 4 ..]
              [ 0xe3001ee0, 0xe34410b2
              , 0xe5912000 -- ldr r2, [r1]
              , 0xe3520001 -- cmp r2, #1
              , 0x1a000008 -- bne to the lock's address
              , 0xe3a02002, 0xe5812000 -- the flag becomes 2
              , 0xe3a02013, 0xe5812008 -- mov r2, #0x13; str r2, [r1, #8]: the lock, held
              , 0xe2812008, 0xe5812004 -- add r2, r1, #8; str r2, [r1, #4]: the pointer the acquire takes
              , 0xe2810004 -- add r0, r1, #4
              , 0xf57ff04f -- dsb
              , acquire .&. 0xffffff .|. 0xeb000000
              , 0xe3000804, 0xe344000c -- r0 = 0x400c0804, the global lock
              , fromHold ]
            ++ zip [freeOwn, freeOwn + 4 ..]
              [ 0xe35c0032 -- cmp r12, #50
              , 0x1a000004 -- bne to the compare
              , 0xe590c000, 0xe35c0013, 0x03a0c000, 0x0580c000 -- the lock 0x13 becomes 0
              , 0xe3a0c032 -- mov r12, #50
              , 0xe35c00c8 -- cmp r12, #200
              , fromFree ]
      unless (all (clear . fst) words') (Left "the control's code is not in clear space")
      unless (wordAt boot motorStarted == 0xe3a00001 && wordAt boot vectorLock == 0xe59f01bc && wordAt boot ownCount == 0xe35c00c8)
        (Left "the motor's start, core 0's vector or the stop in core 1's loop is elsewhere")
      pure (Change motorStarted 0xe3a00001 toArm : Change vectorLock 0xe59f01bc toHold : Change ownCount 0xe35c00c8 toFree : [Change at (wordAt boot at) word | (at, word) <- words'])
  where
    shift = bankShift boot
    clear at = wordAt boot at == (if shift == 0 then 0 else 0xe7f0def0)
    heldArmed arming = do
      unless (shift /= 0) (Left "the image lacks the fault path")
      held <- controlChanges MotorHeldLock boot
      fromHold <- jump (hold + 4 * 17) (vectorLock + 4)
      let armed =
            [ (hold + 24, 0x1a000009), (hold + 36, 0x1a000006) -- both bne to the branch back
            , (hold + 56, 0xe3a0220a) -- mov r2, #0xa0000000: armed, due far ahead
            , (hold + 60, arming)
            , (hold + 64, 0xf57ff04f) -- dsb
            , (hold + 68, fromHold) ]
      pure ([c | c <- held, changeAddress c `notElem` map fst armed] ++ [Change at (wordAt boot at) word | (at, word) <- armed])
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
      unless (all (clear . fst) placed) (Left "the control's code is not in clear space")
      pure (Change motorTimeout 0xe92d4800 toDeny : Change at pad 0x01450000 : [Change place (wordAt boot place) word | (place, word) <- placed])
    firstStore = 0xb28644 + shift
    lastStore = firstStore + 8 * 8
    motorTimeout = 0xff3b3c
    driveTimeout = 0xff38c0
    waitCount = 0xb286c8 + shift
    motorStarted = 0xff39f4
    vectorLock = 0x40258
    arm = 0xb28700 + shift
    hold = 0xb28720 + shift
    free = if shift == 0 then 0xb28760 else freeOwn
    ownCount = 0xb287b8 + shift
    freeOwn = 0xb287c0 + shift
