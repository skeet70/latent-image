{-# LANGUAGE LambdaCase #-}

-- | Publishes the refusers of KD1's guard unit (`replacement/persistence_guard`, `guard-s2`) over stock's NAND program
-- and erase entries and the backup-register writer.
--
-- The twelve request and named entries return what stock returns for a completed write; the five command issuers return
-- stock's operation-failed 11.
module Replacement.RootTask.NandGuards
  ( RowSet (..)
  , parseRowSet
  , Change (..)
  , guardChanges
  , guardsHeld
  , guardsPublished
  , Guard (..)
  , nandGuards
  , backupGuard
  , rootBackupReturn
  , Control (..)
  , parseControl
  , controlChanges
  , entryWord
  , lastWord
  , jump
  , call
  , callsTo
  , branchTarget
  , sliceOf
  , wordAt
  ) where

import Control.Monad (forM, forM_, unless)
import Data.Bits (shiftL, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Unsafe as BU
import Data.List (sortOn)
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import Numeric (showHex)
import Replacement.PersistenceCheck (GuardedImage (..), backupAdmittedFor, imageAdmissions)
import Replacement.RootTask.OperationLog (logClosed)

-- | What a stage publishes: nothing, the 17 NAND entries, or those and the backup-register writer.
data RowSet = NoRows | NandRows | NandAndBackupRows deriving (Eq, Show)

parseRowSet :: String -> Maybe RowSet
parseRowSet = \case
  "none" -> Just NoRows
  "nand" -> Just NandRows
  "nand-backup" -> Just NandAndBackupRows
  _ -> Nothing

data Change = Change {changeAddress :: Word32, changeOld :: Word32, changeNew :: Word32} deriving (Eq, Show)

data Guard = Guard
  { guardIndex :: Word32  -- ^ its place in the unit's `ENTRIES`
  , guardName :: String
  , guardEntry :: Word32
  , guardEnd :: Word32
  , guardStock :: Word32  -- ^ the entry's stock word
  , guardRefuser :: Word32
  } deriving (Eq, Show)

nandGuards :: [Guard]
nandGuards =
  [ Guard 0 "write_physical_blocks" 0x6faf5c 0x6fb058 0xe92d4830 0xaef000
  , Guard 1 "erase_physical_blocks" 0x6fb13c 0x6fb1f4 0xe92d4810 0xaef05c
  , Guard 2 "write_mapped_blocks" 0x6fb38c 0x6fb49c 0xe92d49f0 0xaef0b8
  , Guard 3 "erase_mapped_blocks" 0x6fb57c 0x6fb644 0xe92d4870 0xaef114
  , Guard 4 "write_mapped_blocks_default" 0x6fb644 0x6fb710 0xe92d4830 0xaef170
  , Guard 5 "write_mapped_bytes" 0x6fb7c8 0x6fb904 0xe92d4ff0 0xaef1cc
  , Guard 6 "raw_erase" 0x6a9010 0x6a90ac 0xe92d4870 0xaef228
  , Guard 7 "raw_write" 0x6a9268 0x6a9354 0xe92d48f0 0xaef284
  , Guard 8 "trailer_erase" 0x6a9aa4 0x6a9ac4 0xe92d4800 0xaef2e0
  , Guard 9 "firmware_write" 0x6ab4cc 0x6ab750 0xe92d4ff0 0xaef33c
  , Guard 10 "configuration_flush_all" 0x69fea8 0x69fec8 0xe92d4800 0xaef398
  , Guard 11 "configuration_flush" 0x6a9fdc 0x6aa12c 0xe92d49f8 0xaef3f4
  , Guard 12 "write_pages" 0x6efbac 0x6eff70 0xe92d4ff0 0xaef5e0
  , Guard 13 "write_pages_dma" 0x6f0278 0x6f063c 0xe92d4df0 0xaef63c
  , Guard 14 "write_transfer" 0x6f0f6c 0x6f1440 0xe92d4ff0 0xaef698
  , Guard 15 "erase_block" 0x6f0670 0x6f07f4 0xe92d4830 0xaef6f4
  , Guard 16 "erase_repeated" 0x6f0e18 0x6f0f6c 0xe92d4b70 0xaef750 ]

backupGuard :: Guard
backupGuard = Guard 17 "backup_write" 0x6a59b8 0x6a5aac 0xe92d4830 0xaef4ac

-- | KD1's guard unit from its first refuser to the end of its stacks.
guardUnit :: (Word32, Word32, String)
guardUnit = (0xaef000, 0xaf0e28, "f74286d8c6c83674f8e71359fc5cc5ebe0fec2f5c49e0caf6e08f0e79b2c877a")

-- | The unit's tables: the guarded addresses and the refusals (12 bytes, the status first).
addressTable, refusalTable :: Word32
addressTable = 0xaf0430
refusalTable = 0xaf04c0

-- | The refuser's pointer to its admitted backup writes and the @cmp r4, #bytes@ that ends its search.
admissionPointer, admissionLength :: Word32
admissionPointer = 0xaefb80
admissionLength = 0xaef988

-- | Where the K images' rows go, in the bank's zero bytes between the guard unit and the display storage.
admissionTable :: Word32
admissionTable = 0xaf0e40

deviceFailure, completed :: Word32
deviceFailure = 0xffffff01
completed = 0

-- | The last refusal's words in the journal copier's bank window (`xm1_trace_wire::guard_progress`).
entryWord, lastWord :: Word32
entryWord = 0xb20bf8
lastWord = 0xb20bfc

-- | The unit's `persist_refused_from`, which every refusal but the FIFO guard's enters.
refusalRecord :: Word32
refusalRecord = 0xaef7ac

-- | The code below, above the admitted rows.
progressCode :: Word32
progressCode = 0xaf0f20

-- | Writes `entryWord` then `lastWord` through the uncached alias for a refusal of index 0 to 17. It runs masked on the
-- guard stack and enters with r0 the site, r1 the caller's LR and the extent's offset at @[sp, #8]@. Two cores refusing
-- at once can lose a count.
progressWords :: [Word32]
progressWords =
  [ 0xe92d0030  -- push {r4, r5}
  , 0xe3004384  -- movw r4, #0x384
  , 0xe040c004  -- sub r12, r0, r4
  , 0xe35c0011  -- cmp r12, #17
  , 0x8a000013  -- bhi 1f
  , 0xe59d5010  -- ldr r5, [sp, #16]
  , 0x01a05425  -- lsreq r5, r5, #8        the backup offset is key << 8 | value
  , 0xe3c554ff  -- bic r5, r5, #0xff000000
  , 0xe28cc001  -- add r12, r12, #1
  , 0xe1855c0c  -- orr r5, r5, r12, lsl #24
  , 0xe3004bf8  -- movw r4, #0x0bf8
  , 0xe34440b2  -- movt r4, #0x40b2
  , 0xe5845000  -- str r5, [r4]
  , 0xe5945004  -- ldr r5, [r4, #4]
  , 0xe1a05c25  -- lsr r5, r5, #24
  , 0xe35500ff  -- cmp r5, #255
  , 0x32855001  -- addlo r5, r5, #1
  , 0xe1a05c05  -- lsl r5, r5, #24
  , 0xe7f6c151  -- ubfx r12, r1, #2, #23
  , 0xe185500c  -- orr r5, r5, r12
  , 0xee12ce10  -- mrc p14, 0, r12, c2, c0, 0
  , 0xe24cc901  -- sub r12, r12, #0x4000
  , 0xe35c0003  -- cmp r12, #3
  , 0x13855502  -- orrne r5, r5, #0x800000
  , 0xe5845004  -- str r5, [r4, #4]
  , 0xe8bd0030  -- 1: pop {r4, r5}
  , refusalRecordStock
  ]

-- | @push {r4, r5, r6, r10, r11, lr}@.
refusalRecordStock :: Word32
refusalRecordStock = 0xe92d4c70

-- | `nand_pack_command_bytes`, the application's one store to the command register 0xfff5201c, and its calls.
commandStore :: (Word32, Word32)
commandStore = (0x6dde18, 0x6dde48)

commandCalls :: [Word32]
commandCalls =
  [ 0x6eee4c, 0x6eef7c, 0x6ef380, 0x6ef688, 0x6ef9ec, 0x6efdb8, 0x6f0484, 0x6f04b0, 0x6f07b0, 0x6f0e40, 0x6f1138, 0x6f1160
  , 0x6f1188, 0x6f1438, 0x6f1610, 0x6f1ad4 ]

-- | The code that latches a command by hand through 0xfff52010 and 0xfff52018, each with its callers.
handLatched :: [((Word32, Word32), [Word32])]
handLatched =
  [ ((0x6ee054, 0x6ee0c4), [0x6ee150, 0x6ee1a8, 0x6ee1b0, 0x6ee1b8, 0x6ee1d4])
  , ((0x6ee120, 0x6ee178), [0x6f0588])
  , ((0x6ee178, 0x6ee1fc), []) ]

-- | The identification reads, whose command byte their three callers set: each call and its @mov r0, #command@, two words
-- before it.
identification :: (Word32, Word32)
identification = (0x6eef1c, 0x6eef80)

identificationCalls :: [(Word32, Word32)]
identificationCalls = [(0x6f6c90, 0xe3a00090), (0x6f6d60, 0xe3a00091), (0x6f6de8, 0xe3a0009a)]

-- | The clock chip's register write: the backup-register reader's call and the writer's two.
chipWrite :: (Word32, Word32)
chipWrite = (0x6a57e4, 0x6a5920)

chipWriteCalls :: [Word32]
chipWriteCalls = [0x6a599c, 0x6a5a1c, 0x6a5a98]

-- | The guard unit's own tables name the backup writer.
backupWriterWords :: [(Word32, Word32)]
backupWriterWords = [(0xaf0474, 0x6a59b8), (0xaf0994, 0x6a59b8)]

-- | The serial channel of each row (channel, descriptor) that `peripheral_open_bus` 0x7422c0 opens. The clock chip is
-- channel 9.
channelTable :: Word32
channelTable = 0x818520

busChannels :: [Word32]
busChannels = [3, 3, 3, 2, 2]

-- | The start-up controller and its tables, whose stock state machine never reaches the configuration write at 0x73d3ec.
startupController :: [(Word32, Word32, String)]
startupController =
  [ (0x73dab4, 0x73ec00, "7d5a3ab78debc3488f950c61452f402d8cb3d06b21c98d3c2fdaa745d90e559c")
  , (0x817700, 0x8179a0, "19287a2bd12396876a3724eced5699e5fe68a80e6424d54386e2a86b6b80a926") ]

-- | Boot record 1's program routine, called once from a function nothing enters.
bootRecordProgram, bootRecordCaller :: (Word32, Word32)
bootRecordProgram = (0x2e3c, 0x2e40)
bootRecordCaller = (0x37a0, 0x37a4)

-- | Data words that decode as branches into a guarded body.
branchLikeData :: [(Word32, Word32)]
branchLikeData = [(0x10c9944, 0x6f0f08), (0x12c2ddc, 0x6fb614)]

-- | The changes a row set makes to an FFBOOT. Refused: a parent whose operation log is open, whose guard unit, entries or
-- start-up controller differ from KD1's, or whose code reaches a NAND command other than through a guarded entry.
guardChanges :: RowSet -> B.ByteString -> Either String [Change]
guardChanges rows boot = do
  check (B.length boot >= 0x1000000) "the image is shorter than its guarded code"
  check (logClosed boot) "the operation log is open: core 1 could enter a guard through its erase and program paths"
  forM_ (guardUnit : startupController) $ \(low, high, digest) ->
    check (sha256Hex (sha256 (slice low high)) == digest) ("[" ++ hex low ++ ", " ++ hex high ++ ") differs from KD1's")
  forM_ (backupGuard : nandGuards) $ \guard' -> do
    check (word (guardEntry guard') == guardStock guard') (guardName guard' ++ " does not hold its stock word")
    check (isRefuser guard') (guardName guard' ++ "'s target is not its refuser")
  check (all (== 0) (B.unpack (slice progressCode progressEnd) ++ B.unpack (slice entryWord (lastWord + 4))))
    "the refusal words or their code would replace nonzero bytes"
  let into (low, high) = [(pc, target) | (pc, target) <- branches, target >= low && target < high]
      outside (low, high) = [branch | branch@(pc, _) <- into (low, high), pc < low || pc >= high]
      expect name expected found = check (found == expected)
        (name ++ ": " ++ unwords [hex pc ++ "->" ++ hex target | (pc, target) <- found, (pc, target) `notElem` expected ] ++ missing expected found)
      missing expected found = concat [" missing " ++ hex pc | (pc, target) <- expected, (pc, target) `notElem` found]
  expect "calls of the command store" [(pc, fst commandStore) | pc <- commandCalls] (outside commandStore)
  forM_ commandCalls $ \pc -> check (not (packsWrite pc) || any (`holds` pc) nandGuards)
    ("a program or erase command is packed outside a guarded body at " ++ hex pc)
  forM_ handLatched $ \(extent, callers) -> expect "calls of the hand-latched command path" [(pc, fst extent) | pc <- callers] (outside extent)
  expect "branches past a guarded entry" branchLikeData
    (sortOn fst [branch | guard' <- nandGuards, branch@(_, target) <- outside (guardEntry guard', guardEnd guard'), target /= guardEntry guard'])
  expect "calls of boot record 1's program routine" [(0x3828, fst bootRecordProgram)] (into bootRecordProgram)
  expect "branches to that routine's caller" [] (into bootRecordCaller)
  expect "calls of the identification read" [(pc, fst identification) | (pc, _) <- identificationCalls] (outside identification)
  forM_ identificationCalls $ \(pc, load) -> check (word (pc - 8) == load) ("the identification read at " ++ hex pc ++ " takes another command")
  expect "calls of the clock chip's register write" [(pc, fst chipWrite) | pc <- chipWriteCalls] (outside chipWrite)
  check ([word (channelTable + 8 * row) | row <- [0 .. fromIntegral (length busChannels) - 1]] == busChannels)
    "the serial bus table at 0x818520 opens other channels"
  expect "words naming a command or register routine" backupWriterWords pointers
  published <- forM (guardsOf rows) $ \guard' -> Change (guardEntry guard') (guardStock guard') <$> jump (guardEntry guard') (guardRefuser guard')
  back <- jump progressBranch (refusalRecord + 4)
  hook <- jump refusalRecord progressCode
  admission <- case rows of
    NandAndBackupRows -> do
      admitted <- backupAdmittedFor . KImage <$> rootBackupReturn boot
      forM_ admitted $ \(_, _, _, caller) -> check (callsTo boot (caller - 4) (guardEntry backupGuard))
        ("no backup write returns to " ++ hex caller)
      let table = concat [[key, value, mode, caller] | (key, value, mode, caller) <- admitted]
          length' = fromIntegral (4 * length table)
      check (imageAdmissions word == backupAdmittedFor C1Image) "the guard unit does not hold C1's admitted backup writes"
      check (B.all (== 0) (slice admissionTable (admissionTable + length'))) "the admitted rows would replace nonzero bytes"
      pure (Change admissionPointer (word admissionPointer) admissionTable
        : Change admissionLength (word admissionLength) (word admissionLength .&. 0xffffff00 .|. length')
        : [Change at 0 new | (at, new) <- zip [admissionTable, admissionTable + 4 ..] table, new /= 0])
    _ -> pure []
  pure $ if rows == NoRows then [] else
    sortOn changeAddress (published
      ++ [Change (refusalTable + 12 * guardIndex guard') deviceFailure completed | guard' <- nandGuards, guardIndex guard' < 12]
      ++ [Change at 0 new | (at, new) <- zip [progressCode, progressCode + 4 ..] (progressWords ++ [back])]
      ++ [Change refusalRecord refusalRecordStock hook]
      ++ admission)
  where
    check ok message = unless ok (Left message)
    word = wordAt boot
    slice = sliceOf boot
    progressBranch = progressCode + 4 * fromIntegral (length progressWords)
    progressEnd = progressBranch + 4
    -- A refuser saves r4 and r5 and loads its own index, which selects its entry's address.
    isRefuser guard' = word (guardRefuser guard') == 0xe92d0030 && word (guardRefuser guard' + 48) == 0xe3a00000 .|. guardIndex guard'
      && word (addressTable + 4 * guardIndex guard') == guardEntry guard'
    holds guard' pc = guardEntry guard' <= pc && pc < guardEnd guard'
    -- @mov r0, #0x80@ or @mov r0, #0x60@, four words before the call at every packing site.
    packsWrite pc = word (pc - 16) `elem` [0xe3a00080, 0xe3a00060]
    unnamed = [(low, low + 4) | (low, _) <- commandStore : map fst handLatched] ++ [identification, chipWrite, (guardEntry backupGuard, guardEntry backupGuard + 4)]
    branches = [branch | branch@(_, target) <- directBranches boot, target < 0x10000 || (target >= 0x69f000 && target < 0x700000)]
    pointers = [(at, value) | at <- [0, 4 .. fromIntegral (B.length boot) - 4], let value = word at, value >= 0x6a57e4 && value < 0x6eef80
      , any (\(low, high) -> value >= low && value < high) unnamed]

-- | An image in which every NAND program and erase entry and the backup-register writer enters its refuser, and the
-- backup writer admits the start-up's rows alone.
guardsPublished :: B.ByteString -> Either String ()
guardsPublished boot = do
  unless (B.length boot >= 0x1000000) (Left "the image is shorter than its guarded code")
  forM_ (backupGuard : nandGuards) $ \guard' -> do
    refuse <- jump (guardEntry guard') (guardRefuser guard')
    unless (wordAt boot (guardEntry guard') == refuse) (Left (guardName guard' ++ " is not guarded"))
  hook <- jump refusalRecord progressCode
  unless (wordAt boot admissionPointer == admissionTable && wordAt boot refusalRecord == hook) (Left "the backup writer's admissions or the refusal words are not published")

-- | Refused: an image `guardsPublished` refuses, or whose admitted backup writes are not the K images', each
-- returning from a call of the writer.
guardsHeld :: B.ByteString -> Either String ()
guardsHeld boot = do
  guardsPublished boot
  admitted <- backupAdmittedFor . KImage <$> rootBackupReturn boot
  unless (imageAdmissions (wordAt boot) == admitted) (Left "the admitted backup writes are not the K images'")
  forM_ admitted $ \(_, _, _, caller) -> unless (callsTo boot (caller - 4) (guardEntry backupGuard))
    (Left ("no backup write returns to " ++ hex caller))

guardsOf :: RowSet -> [Guard]
guardsOf = \case
  NoRows -> []
  NandRows -> nandGuards
  NandAndBackupRows -> nandGuards ++ [backupGuard]

-- | The return address of owned Root104's register-0x68 clear: the one call @0x6a59b8(0x22, 0, 0)@ followed by the call of
-- 0x69cfa4, in the body stock's Root104 entry branches to.
rootBackupReturn :: B.ByteString -> Either String Word32
rootBackupReturn boot = do
  root <- ownedRoot boot
  case [pc + 4 | pc <- [root, root + 4 .. root + 0x400], isClear pc] of
    [caller] -> Right caller
    found -> Left ("owned Root104 clears register 0x68 before 0x69cfa4 " ++ show (length found) ++ " times")
  where
    isClear pc = [wordAt boot (pc - 12), wordAt boot (pc - 8), wordAt boot (pc - 4)] == [0xe3a00022, 0xe3a01000, 0xe3a02000]
      && callsTo boot pc (guardEntry backupGuard) && callsTo boot (pc + 4) 0x69cfa4

-- | The owned Root104 body stock's entry branches to.
ownedRoot :: B.ByteString -> Either String Word32
ownedRoot boot = case branchTarget 0x69d160 (wordAt boot 0x69d160) of
  Just root | root >= 0xac0000 -> Right root
  _ -> Left "stock's Root104 entry does not branch to an owned body"

-- | A forced refusal in a guarded image, for an emulator run only.
data Control
  = ForceIssuer Guard  -- ^ owned Root104 calls the issuer once before it opens the record service
  | ForceMapErase  -- ^ the first block-map build erases its last block
  | ForceFifo  -- ^ every SPI0 FIFO-control store takes the masked path

parseControl :: String -> Maybe Control
parseControl name
  | name == "map-erase" = Just ForceMapErase
  | name == "fifo-control" = Just ForceFifo
  | otherwise = case [guard' | guard' <- nandGuards, guardIndex guard' >= 12, guardName guard' == map dash name] of
      [guard'] -> Just (ForceIssuer guard')
      _ -> Nothing
  where dash c = if c == '-' then '_' else c

-- | The changes a control makes to an image that already carries the NAND rows. An issuer that does not return 11 stops
-- Root104 at its self-branch.
controlChanges :: Control -> B.ByteString -> Either String [Change]
controlChanges control boot = do
  forM_ nandGuards $ \guard' -> do
    expected <- jump (guardEntry guard') (guardRefuser guard')
    unless (wordAt boot (guardEntry guard') == expected) (Left (guardName guard' ++ " is not guarded in the control's parent"))
  unless (B.all (== 0) (sliceOf boot controlCode 0xaf1000)) (Left "the control's code would replace nonzero bytes")
  case control of
    ForceMapErase -> do
      -- The last block classifies as in use, and its first tag decodes as none.
      (classify, classifyCode) <- forLastBlock 0x6feb60 0x6fbd2c controlCode 0xe3a00001  -- mov r0, #1
      (decode, decodeCode) <- forLastBlock 0x6feba8 0x6fe9b0 (controlCode + 24) 0xe30f0fff  -- movw r0, #0xffff
      place [classify, decode] (classifyCode ++ decodeCode)
    ForceFifo -> place [Change 0xaef534 0xe1b0c821 0xe3b0c001] []  -- lsrs r12, r1, #16 to movs r12, #1
    ForceIssuer guard' -> do
      root <- ownedRoot boot
      site <- case [pc | pc <- [root, root + 4 .. root + 0x400], callsTo boot pc 0x6ac2b4] of
        [pc] -> Right pc
        _ -> Left "owned Root104 does not open the record service once"
      hook <- call site controlCode
      issue <- call (controlCode + 44) (guardEntry guard')
      resume <- jump (controlCode + 64) 0x6ac2b4
      place [Change site (wordAt boot site) hook]
        ([ 0xe92d4010  -- push {r4, lr}
        , 0xe24dd010  -- sub sp, sp, #16
        , 0xe3a03000  -- mov r3, #0
        , 0xe58d3000  -- str r3, [sp]
        , 0xe30f0fc0  -- movw r0, #0xffc0        block 0x3ff's first page
        , 0xe58d0008  -- str r0, [sp, #8]
        ] ++ arguments (guardName guard') ++
        [ issue
        , 0xe350000b  -- cmp r0, #11
        , 0x1afffffe  -- bne .
        , 0xe28dd010  -- add sp, sp, #16
        , 0xe8bd4010  -- pop {r4, lr}
        , resume ])
  where
    controlCode = 0xaf0f90
    place hooks code = do
      forM_ hooks $ \hook -> unless (wordAt boot (changeAddress hook) == changeOld hook) (Left ("the control's site " ++ hex (changeAddress hook) ++ " is not the parent's"))
      Right (sortOn changeAddress (hooks ++ [Change at 0 new | (at, new) <- zip [controlCode, controlCode + 4 ..] code]))
    -- The map build's call of @helper@ at @site@, with one instruction's answer in its place for the last block.
    forLastBlock site helper at answer = do
      hook <- Change site <$> call site helper <*> call site at
      others <- conditional 0x1a000000 (at + 12) helper
      Right (hook,
        [ 0xe51bc028  -- ldr r12, [r11, #-40]    the block count
        , 0xe24cc001  -- sub r12, r12, #1
        , 0xe15c0004  -- cmp r12, r4
        , others
        , answer
        , 0xe12fff1e ])  -- bx lr
    arguments = \case
      "write_pages_dma" -> [0xe28d0008, 0xe1a01000, 0xe3a02001, 0xe1a03000, nop]  -- the page vector, its rows, one page, a source
      "erase_block" -> [0xe30003ff, nop, nop, nop, nop]
      _ -> [0xe3a01001, 0xe28d2008, nop, nop, nop]  -- one page, a source
    nop = 0xe320f000

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

jump, call :: Word32 -> Word32 -> Either String Word32
jump = conditional 0xea000000
call = conditional 0xeb000000

conditional :: Word32 -> Word32 -> Word32 -> Either String Word32
conditional opcode pc target
  | delta >= -0x2000000 && delta < 0x2000000 && delta `mod` 4 == 0 = Right (opcode .|. (fromInteger (delta `div` 4) .&. 0xffffff))
  | otherwise = Left ("no branch from " ++ hex pc ++ " reaches " ++ hex target)
  where delta = toInteger target - toInteger pc - 8

branchTarget :: Word32 -> Word32 -> Maybe Word32
branchTarget pc word
  | word .&. 0x0e000000 == 0x0a000000 = Just (pc + 8 + (if word .&. 0x800000 /= 0 then (word .&. 0xffffff) .|. 0xff000000 else word .&. 0xffffff) `shiftL` 2)
  | otherwise = Nothing

-- | Whether @pc@ holds an unconditional @bl target@.
callsTo :: B.ByteString -> Word32 -> Word32 -> Bool
callsTo boot pc target = wordAt boot pc .&. 0xff000000 == 0xeb000000 && branchTarget pc (wordAt boot pc) == Just target

directBranches :: B.ByteString -> [(Word32, Word32)]
directBranches boot = [(pc, target) | pc <- [0, 4 .. fromIntegral (B.length boot) - 4], Just target <- [branchTarget pc (wordAt boot pc)]]

sliceOf :: B.ByteString -> Word32 -> Word32 -> B.ByteString
sliceOf boot low high = B.take (fromIntegral (high - low)) (B.drop (fromIntegral low) boot)

wordAt :: B.ByteString -> Word32 -> Word32
wordAt boot address = byte 0 .|. byte 1 `shiftL` 8 .|. byte 2 `shiftL` 16 .|. byte 3 `shiftL` 24
  where byte i = fromIntegral (BU.unsafeIndex boot (fromIntegral address + i))
