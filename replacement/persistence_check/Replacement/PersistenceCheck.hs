-- | Body-B candidate C1's persistence inventory as a link-time check (brief §4.2): the retained
-- device-writer entries, and every reference an image's code or data makes to one.
--
-- A reference is a relocation --emit-relocs kept whose resolved target is an entry (branches,
-- literal words, MOVW/MOVT pairs, calls through linker-script symbols), a direct A32 branch or an
-- A32 MOVW/MOVT pair in an executable section (linker thunks carry no relocation), or an aligned
-- word of an allocated section holding an entry or entry | 1 (literal pools, tables). Each is
-- placed in its containing symbol. A reference is admitted only inside a declared boundary stub
-- that nothing in the image references; the C1 image must have no other. The base bank is checked
-- the same way and shows its live writer paths.
module Replacement.PersistenceCheck
  ( Writer (..)
  , WriterClass (..)
  , Stub (..)
  , Reference (..)
  , ReferenceKind (..)
  , Finding (..)
  , Report (..)
  , writers
  , stubs
  , checkImage
  , reportFailed
  , missingGuards
  , GuardedImage (..)
  , backupAdmittedFor
  , imageAdmissions
  , backupAdmitted
  , backupAdmissionsExact
  ) where

import ArmElf
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (nub, sortOn)
import qualified Data.Set as S
import Data.Word (Word32)

-- | C1's persistence lock (`replacement/persistence_guard`, C1Writers' `writers.md` guard list):
-- the five NAND command issuers, the only packers of program and erase commands.
issuerGuards :: [(Word32, String)]
issuerGuards =
  [ (0x6efbac, "xm1_c1_guard_write_pages")
  , (0x6f0278, "xm1_c1_guard_write_pages_dma")
  , (0x6f0f6c, "xm1_c1_guard_write_transfer")
  , (0x6f0670, "xm1_c1_guard_erase_block")
  , (0x6f0e18, "xm1_c1_guard_erase_repeated")
  ]

-- | The NAND driver's write and erase request entries, the named firmware, raw and
-- adjustment-area writers, the backup-register writer, and the built-in flash charger's start
-- (`flash_start_output`, the only code that turns the charger on; C1 does not charge the flash).
lockGuards :: [(Word32, String)]
lockGuards =
  [ (0x6faf5c, "xm1_c1_guard_write_physical_blocks")
  , (0x6fb13c, "xm1_c1_guard_erase_physical_blocks")
  , (0x6fb38c, "xm1_c1_guard_write_mapped_blocks")
  , (0x6fb57c, "xm1_c1_guard_erase_mapped_blocks")
  , (0x6fb644, "xm1_c1_guard_write_mapped_blocks_default")
  , (0x6fb7c8, "xm1_c1_guard_write_mapped_bytes")
  , (0x6a9010, "xm1_c1_guard_raw_erase")
  , (0x6a9268, "xm1_c1_guard_raw_write")
  , (0x6a9aa4, "xm1_c1_guard_trailer_erase")
  , (0x6ab4cc, "xm1_c1_guard_firmware_write")
  , (0x69fea8, "xm1_c1_guard_configuration_flush_all")
  , (0x6a9fdc, "xm1_c1_guard_configuration_flush")
  , (0x6a59b8, "xm1_c1_guard_backup_write")
  , (0x6b5b40, "xm1_c1_guard_flash_start_output")
  ]

-- | Guards published over an instruction inside a stock function rather than its entry, with that
-- function's entry:
-- `driver_write_output_word_1c`'s `orr r3, r3, r1` at 0x64c5e0, the FIFO-control mask
-- (`replacement/persistence_guard`, `fifo_control_value`).
siteGuards :: [(Word32, Word32, String)]
siteGuards = [(0x64c5e0, 0x64c4e0, "xm1_c1_guard_fifo_control")]

data WriterClass = SerialBackup | Nand | DcfNumbering | FlashCharger deriving (Eq, Show)

-- | A retained entry whose call ends in a persistent write.
data Writer = Writer
  { writerEntry :: Word32
  , writerName :: String
  , writerClass :: WriterClass
  , writerEvidence :: String
  } deriving (Eq, Show)

decomp :: String
decomp = "x70view c44204c8c1c87e00ed15a7d33572968afadd1b29"

-- | The device-writer entries, X-M1 1.50 image 4 (the writers inventory of #186).
writers :: [Writer]
writers =
  [ Writer 0x006a59b8 "power_pin_write_field" SerialBackup "serial backup field write: 0x6a59f4 -> 0x6a57e4 -> 0x6a5750, port channel 1 (bytes)"
  , Writer 0x006a6ddc "profile_sync_header" SerialBackup "bl 0x6a59b8 at 0x6a6e4c (bytes)"
  , Writer 0x006a7ea4 "profile_set_counter" SerialBackup "bl 0x6a6ddc at 0x6a7ef0 (bytes)"
  , Writer 0x006a5ed0 "power_write_clock_counter" SerialBackup "fields 0xd, 9..0xc, 0xd, 0xe through bl 0x6a59b8 at 0x6a5f6c..0x6a5fcc (bytes)"
  , Writer 0x006a5c08 "power_pin_write_f0" SerialBackup "bl 0x6a59b8 at 0x6a5c34..0x6a5c8c (bytes)"
  , Writer 0x006a59bc "power_pin_write_field past its first instruction" SerialBackup "the backup guard's admission continuation (persistence_guard, cfg guard_backup_admit*)"
  , Writer 0x006a86c4 "metadata_refresh_if_changed" Nand ("custom-block refresh, record_append_request (" ++ decomp ++ ", tu_006a7974.c:518)")
  , Writer 0x006ac7d4 "record_append_request" Nand "stock record store append entry (record_store_carrier .entry_append)"
  , Writer 0x006ac984 "record_wrapper_rotate_all" Nand "stock record store erase-all entry (record_store_carrier .entry_erase_all)"
  , Writer 0x006aab1c "record_raw_write_0" Nand "record_store_carrier/imports.ld"
  , Writer 0x006aa94c "record_raw_write_1" Nand "record_store_carrier/imports.ld"
  , Writer 0x006ab07c "record_raw_write_2" Nand "record_store_carrier/imports.ld"
  , Writer 0x006ab2f4 "record_raw_write_3" Nand "record_store_carrier/imports.ld"
  , Writer 0x006aacb8 "record_raw_write_4" Nand "record_store_carrier/imports.ld"
  , Writer 0x006aabd8 "record_raw_erase_0" Nand "record_store_carrier/imports.ld"
  , Writer 0x006aaa08 "record_raw_erase_1" Nand "record_store_carrier/imports.ld"
  , Writer 0x006ab1e0 "record_raw_erase_2" Nand "record_store_carrier/imports.ld"
  , Writer 0x006ab458 "record_raw_erase_3" Nand "record_store_carrier/imports.ld"
  , Writer 0x006aad40 "record_raw_erase_4" Nand "record_store_carrier/imports.ld"
  , Writer 0x006fc4cc "nand_erase_physical_blocks" Nand ("application NAND physical erase (" ++ decomp ++ ")")
  , Writer 0x006fc638 "nand_write_physical_blocks" Nand ("application NAND physical write (" ++ decomp ++ ")")
  , Writer 0x0071141c "storage_file_update_numbering_after_step" DcfNumbering "file_service_after_written_close -> 0x715a2c -> profile_set_counter"
  , Writer 0x00715a2c "storage_set_timing_options" DcfNumbering ("DCF persisted pair write (" ++ decomp ++ ", storage_reserved_pages.c:17)")
  ]
  ++ [Writer entry ("guarded " ++ name) (if entry == 0x006b5b40 then FlashCharger else Nand) "persistence guard entry (writers.md, guard list)" | (entry, name) <- issuerGuards ++ lockGuards, entry /= 0x006a59b8]

-- | A boundary stub that holds a writer reference; admitted only while nothing references it.
data Stub = Stub {stubSymbol :: String, stubSource :: String} deriving (Eq, Show)

stubs :: [Stub]
stubs = [Stub "xm1_storage_write" "replacement/property_service/storage-boundary.S: retained_call xm1_storage_write, xm1_backup_write6a59b8"]

-- | The persistence lock's table of the entries it refuses (`replacement/persistence_guard`): its
-- words name writers as data the refusers record, never as a call target.
guardTable :: String
guardTable = "XM1_C1_GUARD_ADDRESSES"

-- | The backup guard's admission continuation: under an admission cfg its trampoline replays the
-- displaced `push` and loads pc from a literal 0x6a59bc. Admitted only in that trampoline.
backupPassThrough :: (Word32, String)
backupPassThrough = (0x006a59bc, "xm1_c1_guard_backup_write")

data ReferenceKind = Relocated | Branch | MovPair | LiteralWord deriving (Eq, Ord, Show)

data Reference = Reference
  { referenceSite :: Word32
  , referenceKind :: ReferenceKind
  , referenceHolder :: Maybe String
  } deriving (Eq, Show)

data Finding = Finding
  { findingWriter :: Writer
  , findingSymbols :: [String]       -- ^ symbols naming the entry (linker-script bindings)
  , findingAdmitted :: [Reference]   -- ^ inside a declared stub nothing references
  , findingRefused :: [Reference]    -- ^ every other reference
  } deriving (Eq, Show)

data Report = Report
  { reportFindings :: [Finding]
  , reportLiveStubs :: [(String, [Reference])]  -- ^ declared stubs something references, and the references
  , reportGuards :: [(Word32, String, Maybe Word32)]  -- ^ guarded entry, refuser, the refuser's linked address
  , reportBackupAdmitted :: Maybe [(Word32, Word32, Word32, Word32)]  -- ^ the backup guard's admitted (key, value, mode, caller LR)
  } deriving (Eq, Show)

-- | Which image a guard's admitted backup writes belong to: C1, or a K image, with the return address of owned Root104's
-- register-0x68 clear.
data GuardedImage = C1Image | KImage Word32 deriving (Eq, Show)

-- | The backup writes an image performs, as (key, value, mode, caller LR). C1 (`writers.md`): boot's register 0x68 = 0x00
-- (key 0x22 from the call at 0x69d20c), power-off's register 0x60 = 0xf0 (key 0x05 from `power_pin_write_f0`'s call at
-- 0x6a5c8c), and boot's masked clear of register 0x60 bit 2 (key 0x07, mode 1, from the calls returning to 0x6a5b34 and
-- 0x69d0c0). A K image adds the rest of stock's power control and the clock chip's fixed set-up after a power loss.
backupAdmittedFor :: GuardedImage -> [(Word32, Word32, Word32, Word32)]
backupAdmittedFor image = (0x22, 0x00, 0, rootCaller) : (0x05, 0xf0, 0, 0x006a5c90) : (0x07, 0x00, 1, 0x006a5b34) : (0x07, 0x00, 1, 0x0069d0c0) : added
  where
    (rootCaller, added) = case image of
      C1Image -> (0x0069d210, [])
      KImage caller -> (caller,
        [ (0x00, 0x02, 0, 0x0069cfd0), (0x01, 0x02, 0, 0x0069cfe0), (0x02, 0xf0, 0, 0x0069cff0), (0x03, 0x0e, 0, 0x0069d000), (0x04, 0x02, 0, 0x0069d010)
        , (0x05, 0xf0, 0, 0x0069d020), (0x07, 0x00, 1, 0x0069d04c), (0x05, 0xf0, 0, 0x0069d0a0), (0x07, 0x00, 1, 0x0069d158), (0x05, 0xf4, 0, 0x006a5c00) ])

-- | The rows the KD1 guard unit in a fixed image compares against, through its table pointer and its length
-- (@cmp r4, #bytes@).
imageAdmissions :: (Word32 -> Word32) -> [(Word32, Word32, Word32, Word32)]
imageAdmissions word =
  [(word at, word (at + 4), word (at + 8), word (at + 12)) | offset <- [0, 16 .. bytes - 1], let at = word 0xaefb80 + offset]
  where bytes = word 0xaef988 .&. 0xff

backupAdmitted :: [(Word32, Word32, Word32, Word32)]
backupAdmitted = backupAdmittedFor C1Image

-- | The image's `XM1_C1_GUARD_BACKUP_ADMITTED` (when it links one) holds exactly `backupAdmitted`.
backupAdmissionsExact :: Report -> Bool
backupAdmissionsExact report = maybe True (== backupAdmitted) (reportBackupAdmitted report)

-- | Guards the image does not link as an aligned function.
missingGuards :: Report -> [String]
missingGuards report = [name | (_, name, linked) <- reportGuards report, maybe True ((/= 0) . (.&. 3)) linked]

reportFailed :: Report -> Bool
reportFailed = any (not . null . findingRefused) . reportFindings

-- | Every writer, the symbols naming it and the references to it.
checkImage :: Elf -> Either String Report
checkImage elf = do
  relocations <- addressRelocations elf
  let wanted target = S.member (target .&. 0xfffffffe) entries || any (\(_, low, high) -> low <= target && target < high) stubSpans
      located = filter (\(_, _, target) -> wanted target) $
        [(addressSite r, Relocated, addressTarget r) | r <- relocations]
        ++ [(site, Branch, target) | (site, word) <- sectionWords sectionExecutable, Just target <- [directBranchTarget site word]]
        ++ [(site, LiteralWord, word) | (site, word) <- sectionWords (const True)]
        ++ movPairs (sectionWords sectionExecutable)
      referencesTo predicate = sortOn referenceSite (nub [Reference site kind (holder site) | (site, kind, target) <- located, predicate (target .&. 0xfffffffe)])
      liveStubs = [ (name, incoming)
                  | (name, low, high) <- stubSpans
                  , let incoming = filter (\r -> not (low <= referenceSite r && referenceSite r < high)) (referencesTo (\target -> low <= target && target < high))
                  , not (null incoming) ]
      deadStubs = S.fromList [name | (name, _, _) <- stubSpans, name `notElem` map fst liveStubs]
      admitted writer r = maybe False (`S.member` deadStubs) (referenceHolder r)
        || (referenceKind r == LiteralWord && referenceHolder r == Just guardTable)
        || (writerEntry writer == fst backupPassThrough && referenceKind r == LiteralWord && referenceHolder r == Just (snd backupPassThrough))
      finding writer =
        let refs = referencesTo (== writerEntry writer)
        in Finding writer
             [symbolName s | s <- elfSymbols elf, symbolValue s .&. 0xfffffffe == writerEntry writer, symbolSection s /= Undefined, not (null (symbolName s))]
             (filter (admitted writer) refs) (filter (not . admitted writer) refs)
  pure (Report (map finding writers) liveStubs guards admittedTable)
 where
  admittedTable = case [s | s <- elfSymbols elf, symbolName s == "XM1_C1_GUARD_BACKUP_ADMITTED", symbolSection s `notElem` [Undefined, Absolute]] of
    s : _ ->
      let ws = [w | (address, w) <- sectionWords (const True), symbolValue s <= address, address < symbolValue s + symbolSize s]
          rows (a : b : c : d : rest) = (a, b, c, d) : rows rest
          rows _ = []
      in Just (rows ws)
    [] -> Nothing
  guards = [ (entry, name, case [symbolValue s | s <- elfSymbols elf, symbolName s == name, symbolSection s `notElem` [Undefined, Absolute]] of
               value : _ -> Just value
               [] -> Nothing)
           | (entry, name) <- issuerGuards ++ lockGuards ++ [(site, name) | (site, _, name) <- siteGuards] ]
  entries = S.fromList (map writerEntry writers)
  stubSpans = [ (stubSymbol stub, symbolValue symbol, symbolValue symbol + max 4 (symbolSize symbol))
              | stub <- stubs, symbol <- elfSymbols elf, symbolName symbol == stubSymbol stub, symbolSection symbol `notElem` [Undefined, Absolute] ]
  bytes = elfBytes elf
  -- Aligned little-endian words of the allocated PROGBITS sections that pass `keep`.
  sectionWords keep =
    [ (sectionAddress section + offset, fileWord (fromIntegral (sectionOffset section + offset)))
    | section <- elfSections elf, sectionAllocated section, sectionType section == 1, keep section
    , sectionAddress section .&. 3 == 0, sectionSize section >= 4
    , offset <- [0, 4 .. sectionSize section - 4] ]
  fileWord :: Int -> Word32
  fileWord at = foldr (\index acc -> acc * 256 + fromIntegral (B.index bytes (at + index))) 0 [0 .. 3 :: Int]
  -- An A32 MOVT and the MOVW to the same register at most four instructions before it.
  movPairs = go []
   where
    go _ [] = []
    go previous ((site, word) : rest) =
      [ (site, MovPair, (immediate word `shiftL` 16) .|. immediate low)
      | word .&. 0x0ff00000 == 0x03400000
      , (lowSite, low) <- take 1 [p | p@(_, candidate) <- previous, candidate .&. 0x0ff00000 == 0x03000000, register candidate == register word]
      , lowSite + 16 >= site ]
        ++ go (take 4 ((site, word) : previous)) rest
  immediate word = ((word `shiftR` 4) .&. 0xf000) .|. (word .&. 0xfff)
  register word = (word `shiftR` 12) .&. 15
  holders = sortOn symbolValue
    [ s | s <- elfSymbols elf, symbolSection s `notElem` [Undefined, Absolute]
    , not (null (symbolName s)), take 1 (symbolName s) /= "$" ]
  holder site = case [s | s <- reverse (takeWhile ((<= site) . symbolValue) holders), symbolSize s == 0 || site < symbolValue s + symbolSize s] of
    s : _ -> Just (symbolName s)
    [] -> Nothing
