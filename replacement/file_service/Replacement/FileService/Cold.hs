module Replacement.FileService.Cold
  ( ColdFileService (..), Span (..), Entry (..), FileOperation (..), Boundary (..), ReceiptPlacement (..)
  , JournalProbePlacement (..), JournalPlace (..), journalPlace, FileServiceCut (..), JournalRows (..), bindColdFileService, selectFileServiceCut
  , bindJournalRows, journalPlanAddress
  ) where

import qualified ArmElf as E
import Control.Monad (forM, forM_, unless)
import Data.Bits ((.&.), shiftL, shiftR)
import qualified Data.ByteString as B
import Data.Int (Int32)
import Data.List (partition, sortOn, stripPrefix)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import Data.Word (Word32)
import Replacement.FileService.Native (Extent (..))
import Replacement.FileService.StockRole (retiredRegions)

data Span = Span { spanAddress :: Word32, spanBytes :: B.ByteString }

data Entry = Entry { entryName :: String, entrySite :: Word32, entryTarget :: Word32 }

data FileOperation = Open | Read | Close deriving (Eq, Show)

data Boundary = Boundary { boundaryOperation :: FileOperation, boundaryCall :: Word32 }

data ReceiptPlacement = ReceiptPlacement { receiptBase :: Word32, receiptLength :: Word32 }

data JournalProbePlacement = JournalProbePlacement
  { journalProbeBase :: Word32, journalProbeBytes :: Word32, journalProbeReceipt :: Word32
  , journalCut :: FileServiceCut, journalPlaced :: Maybe JournalPlace }

-- | Where a linked startup journal writes: slots of `xm1trace.bin`, whose first sector the stage puts into the words at
-- the address, and with the second also the card area before the first partition.
data JournalPlace = InFile Word32 | InFileAndArea Word32 deriving (Eq, Show)

journalPlace :: ColdFileService -> Maybe JournalPlace
journalPlace service = journalPlaced =<< coldJournalProbe service

-- | The address of the words a stage binds to a card's layout.
journalPlanAddress :: JournalProbePlacement -> Maybe Word32
journalPlanAddress probe = case journalPlaced probe of
  Just (InFile address) -> Just address
  Just (InFileAndArea address) -> Just address
  Nothing -> Nothing

-- | `WholeFileServiceJournalTail` is every entry but mediamsg routing; `JournalTailEntries` is the two entries the
-- tail stage publishes over a `WholeFileServiceJournal` image, post and the media task. `MediaRouteEntry` is routing.
data FileServiceCut = WholeFileService | WholeFileServiceJournal | WholeFileServiceJournalTail | JournalTailEntries
  | MediaRouteEntry
  | ReadWorkersOnly | JournalReadProbe | JournalWriteProbe | JournalStartupProbe | JournalStartupWorkers
  | JournalStartupControl
  deriving (Eq)

-- | The journal probe a cut's ELF must carry.
probeCut :: FileServiceCut -> Maybe FileServiceCut
probeCut WholeFileServiceJournal = Just JournalStartupProbe
probeCut WholeFileServiceJournalTail = Just JournalStartupProbe
probeCut JournalTailEntries = Just JournalStartupProbe
probeCut MediaRouteEntry = Just JournalStartupProbe
probeCut JournalStartupWorkers = Just JournalStartupProbe
probeCut JournalStartupControl = Just JournalStartupControl
probeCut cut
  | cut `elem` [JournalReadProbe, JournalWriteProbe, JournalStartupProbe] = Just cut
  | otherwise = Nothing

data ColdFileService = ColdFileService
  { coldBody :: Span
  , coldAreaCode :: [Span] -- ^ The code of the journal's copy in the card area, in the bank but apart from the body.
  , coldRetired :: [Span]
  , coldEntries :: [Entry]
  , coldBoundaries :: [Boundary]
  , coldFileReceipt :: Maybe ReceiptPlacement
  , coldJournalProbe :: Maybe JournalProbePlacement
  }

selectFileServiceCut :: FileServiceCut -> ColdFileService -> Either String ColdFileService
selectFileServiceCut cut service
  | probeCut cut /= (journalCut <$> coldJournalProbe service) =
      Left "the journal probe must use its own cold cut"
selectFileServiceCut WholeFileService service = Right service
selectFileServiceCut WholeFileServiceJournal service =
  selectAllBut ["post", "route", "media_task"] service
selectFileServiceCut WholeFileServiceJournalTail service =
  selectAllBut ["route"] service
selectFileServiceCut JournalTailEntries service =
  selectWorkers [(0x71fde4, "post"), (0x71fe7c, "media_task")] service
selectFileServiceCut MediaRouteEntry service =
  selectWorkers [(0x721578, "route")] service
selectFileServiceCut JournalReadProbe service = Right service
selectFileServiceCut JournalWriteProbe service = Right service
selectFileServiceCut JournalStartupProbe service =
  selectWorkers [(0x7120d8, "volume_attach_worker")] service
selectFileServiceCut JournalStartupWorkers service =
  selectWorkers [(0x7120d8, "volume_attach_worker"), (0x71a8a0, "rebuild_catalog_worker"),
    (0x71e3a4, "find_first_entry_worker"), (0x715a58, "capacity_worker")] service
selectFileServiceCut JournalStartupControl service =
  selectWorkers [(0x7120d8, "volume_attach_worker"), (0x71a8a0, "rebuild_catalog_worker"),
    (0x71e3a4, "find_first_entry_worker"), (0x715a58, "capacity_worker")] service
selectFileServiceCut ReadWorkersOnly service = do
  case coldFileReceipt service of
    Nothing -> Left "the read-worker cut requires its file receipt"
    Just _ -> pure ()
  selectWorkers [(0x7115a4, "open_worker"), (0x71edbc, "read_worker"),
    (0x711768, "close_worker"), (0x71eca4, "seek_worker")] service

selectWorkers :: [(Word32, String)] -> ColdFileService -> Either String ColdFileService
selectWorkers workers service = do
  selected <- mapM publication workers
  pure service { coldRetired = map fst selected, coldEntries = map snd selected }
  where
    publication (site, name) = do
      entry <- case [entry | entry <- coldEntries service, entryName entry == name, entrySite entry == site] of
        [entry] -> Right entry
        _ -> Left ("worker publication is missing or ambiguous: " ++ name)
      (,) <$> publicationSpan site service <*> pure entry

-- | The cut that keeps every veneer but the named stock entries: the stage publishes those entries
-- only, so the rest of each stock function stays as the parent has it.
selectAllBut :: [String] -> ColdFileService -> Either String ColdFileService
selectAllBut excluded service = do
  selected <- mapM publication [entry | entry <- coldEntries service, entryName entry `notElem` excluded]
  pure service { coldRetired = map fst selected, coldEntries = map snd selected }
  where
    publication entry = (,) <$> publicationSpan (entrySite entry) service <*> pure entry

publicationSpan :: Word32 -> ColdFileService -> Either String Span
publicationSpan site service = case ([B.take 4 (B.drop (fromIntegral (site - start)) bytes)
  | Span start bytes <- coldRetired service, start <= site, toInteger site + 4 <= toInteger start + toInteger (B.length bytes)],
  [entry | entry <- coldEntries service, entrySite entry == site]) of
  ([bytes], [entry]) -> do
    let word = sum [fromIntegral (B.index bytes index) `shiftL` (8 * index) | index <- [0..3]] :: Word32
        delta = (fromIntegral (word `shiftL` 8) :: Int32) `shiftR` 6
    unless (word .&. 0xff000000 == 0xea000000 && site + 8 + fromIntegral delta == entryTarget entry)
      (Left ("worker publication has the wrong target: " ++ entryName entry))
    pure (Span site bytes)
  _ -> Left "worker publication is missing or ambiguous"

-- | The startup journal's row table as the linked writer declares it (`xm1_trace_wire::journal_rows`).
data JournalRows = JournalRows
  { rowsTable, rowsFirstRow, rowsTableEnd, rowsSlotStart, rowsSlotEnd :: Word32, rowsWindows :: [(Word32, Word32)] }

bindJournalRows :: B.ByteString -> Either String JournalRows
bindJournalRows input = do
  elf <- E.parseElf input
  let symbols = E.globalSymbols elf
      absolute name = case [E.symbolValue s | s <- symbols, E.symbolName s == name, E.symbolSection s == E.Absolute] of
        [value] -> Right value
        _ -> Left ("missing or duplicate journal row bound: " ++ name)
  table <- absolute "XM1_JOURNAL_TABLE"
  firstRow <- absolute "XM1_JOURNAL_FIRST_ROW"
  tableEnd <- absolute "XM1_JOURNAL_TABLE_END"
  slotStart <- absolute "XM1_JOURNAL_ROWS"
  slotEnd <- absolute "XM1_JOURNAL_ROWS_END"
  (at, size) <- case [(E.symbolValue s, E.symbolSize s) | s <- symbols, E.symbolName s == "XM1_JOURNAL_WINDOWS", E.symbolSection s /= E.Undefined] of
    [found] -> Right found
    _ -> Left "missing or duplicate journal row windows"
  words' <- mapM (\address -> maybe (Left "journal row windows are not backed by the ELF") Right (E.wordAt elf address))
    [at, at + 4 .. at + size - 4]
  let pairs (low : high : rest) = (low, high) : pairs rest
      pairs _ = []
      windows = pairs words'
  unless (size > 0 && size `mod` 8 == 0 && all (uncurry (<)) windows && table < firstRow && firstRow < tableEnd
    && slotStart < slotEnd && slotEnd <= 4096)
    (Left "journal row bounds are inconsistent")
  pure (JournalRows table firstRow tableEnd slotStart slotEnd windows)

bindColdFileService :: B.ByteString -> Either String ColdFileService
bindColdFileService input = do
  elf <- E.parseElf input
  let symbols = E.globalSymbols elf
      unique name = case [E.symbolValue s | s <- symbols, E.symbolName s == name, E.symbolSection s /= E.Undefined] of
        [value] -> Right value
        _ -> Left ("missing or duplicate file service bound: " ++ name)
      low = E.sectionAddress
      end section = toInteger (low section) + toInteger (E.sectionSize section)
      within start finish section = low section >= start && end section <= toInteger finish
      (probeStorage, allocated) = partition ((`elem` [".bss.journal_probe", ".bss.journal_writer"]) . E.sectionName)
        (sortOn low [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0])
      (areaCode, others) = partition ((`elem` map fst areaExtents) . E.sectionName) allocated
      areaExtents = [(".text.card_area", (0xaecac0, 0xaece00)), (".text.journal_area", (0xaee8b0, 0xaef000))]
      (storage, sections) = partition ((== ".bss.file_receipt") . E.sectionName) others
      bytes section = B.take (fromIntegral (E.sectionSize section)) (B.drop (fromIntegral (E.sectionOffset section)) input)
      sectionSpan section = Span (low section) (bytes section)
  start <- unique "__fixed_body_start"
  finish <- unique "__fixed_body_end"
  let (body, retired) = partition (within start finish) sections
      code = filter E.sectionExecutable body
      executableStart address = any (\s -> low s <= address && toInteger address < end s) (code ++ filter E.sectionExecutable areaCode)
      functions = Set.fromList [E.symbolValue s | s <- E.elfSymbols elf, E.symbolKind s == E.FunctionSymbol,
        E.symbolSection s /= E.Undefined, executableStart (E.symbolValue s)]
      veneerSymbols = [(E.symbolValue s, (name, E.symbolSize s)) | s <- symbols,
        E.symbolKind s == E.FunctionSymbol, Just name <- [stripPrefix "xm1_file_service_entry_" (E.symbolName s)]]
      veneers = Map.fromList veneerSymbols
      isVeneerCode startAddress = any (\s -> E.sectionExecutable s && low s <= startAddress && toInteger startAddress < end s) retired
      wordAt address = maybe (Left "file service publication is not backed by the ELF") Right (E.wordAt elf address)
  unless (start == 0xae0000 && finish > start && finish <= 0xaf0000
    && not (null code) && not (null retired) && any ((== start) . low) body && any ((== toInteger finish) . end) body
    && and [end a <= toInteger (low b) | (a,b) <- zip sections (drop 1 sections)]
    && all (\s -> E.sectionType s == 1 && not (E.sectionWritable s) && low s `mod` 4 == 0 && E.sectionSize s `mod` 4 == 0) sections
    && all (\s -> any (\(Extent a b) -> within a b s) retiredRegions) retired
    && all (\segment -> not (E.loadSegment segment && E.segmentWritable segment && E.segmentExecutable segment)) (E.elfSegments elf))
    (Left "file service sections leave the immutable cold bank or retired stock extents")
  unless (and [within from to s && E.sectionExecutable s && not (E.sectionWritable s) && E.sectionSize s `mod` 4 == 0
      | s <- areaCode, Just (from, to :: Word32) <- [lookup (E.sectionName s) areaExtents]])
    (Left "the code of the journal's copy leaves its extents")
  unless (length veneerSymbols == 63 && Map.size veneers == 63 && all isVeneerCode (Map.keys veneers))
    (Left "file service link does not define exactly 63 distinct stock-address veneers")
  entries <- forM (Map.toAscList veneers) $ \(address, (name, size)) -> do
    word <- wordAt address
    let delta = (fromIntegral (word `shiftL` 8) :: Int32) `shiftR` 6
        target = address + 8 + fromIntegral delta
    unless (size == 4 && address `mod` 4 == 0 && word .&. 0xff000000 == 0xea000000 && Set.member target functions)
      (Left ("file service veneer does not branch to a linked function: " ++ name))
    pure (Entry name address target)
  forM_ retired $ \section -> forM_ [low section, low section+4 .. fromInteger (end section)-4] $ \address ->
    unless (Map.member address veneers) $ do
      word <- wordAt address
      unless (word == 0xe7f000f0) (Left "retired file service body is not filled with the expected traps")
  receipt <- case storage of
    [] -> pure Nothing
    [section] -> do
      let base = low section
          size = E.sectionSize section
      at <- unique "XM1_COLD_FILE_RECEIPT"
      unless (base == 0xadff20 && size == 96 && at == base && end section <= toInteger start
        && E.sectionType section == 8 && E.sectionWritable section && not (E.sectionExecutable section))
        (Left "cold file receipt differs from its reserved writable extent")
      pure (Just (ReceiptPlacement base size))
    _ -> Left "cold file receipt extent is not unique"
  probe <- case probeStorage of
    [] -> pure Nothing
    [section] -> do
      -- The startup ring of 52 records, or of KD1's 53.
      let (cut, pagesName, receiptName, receiptOffset, extents) = case E.sectionName section of
            ".bss.journal_writer" ->
              let kind = if any ((== "XM1_JOURNAL_STARTUP_RECEIPT") . E.symbolName) symbols
                    then if any ((== "XM1_JOURNAL_STARTUP_CONTROL") . E.symbolName) symbols
                      then JournalStartupControl else JournalStartupProbe
                    else JournalWriteProbe
              in (kind, "XM1_JOURNAL_WRITER_PAGE",
                if kind == JournalStartupProbe || kind == JournalStartupControl then "XM1_JOURNAL_STARTUP_RECEIPT" else "XM1_JOURNAL_WRITER_RECEIPT", 0x1020,
                if kind == JournalStartupProbe || kind == JournalStartupControl then [0x18b0, 0x18c0] else [0x1040])
            _ -> (JournalReadProbe, "XM1_JOURNAL_PROBE_PAGES", "XM1_JOURNAL_PROBE_RECEIPT", 8192, [8208])
      pages <- unique pagesName
      probeReceipt <- unique receiptName
      unless (finish <= pages && pages == 0xaed000 && probeReceipt == pages + receiptOffset
        && low section == pages && E.sectionSize section `elem` extents
        && E.sectionType section == 8 && E.sectionWritable section && not (E.sectionExecutable section))
        (Left "cold journal probe differs from its reserved writable extent")
      plan <- if cut == JournalStartupProbe || cut == JournalStartupControl then do
          address <- unique "XM1_JOURNAL_CARD_LAYOUT"
          unless (address `mod` 4 == 0 && any (\s -> not (E.sectionExecutable s)
            && low s <= address && toInteger address + 16 <= end s) body)
            (Left "startup journal card layout leaves the immutable bank")
          wordsAt <- mapM wordAt [address, address + 4 .. address + 12]
          unless (wordsAt == [0x31504a53, 0, 0, 0]) (Left "startup journal is already bound or its layout ABI changed")
          pure (Just ((if any ((== ".text.journal_area") . E.sectionName) areaCode then InFileAndArea else InFile) address))
        else pure Nothing
      pure (Just (JournalProbePlacement pages (E.sectionSize section) probeReceipt cut plan))
    _ -> Left "cold journal probe extent is not unique"
  relocations <- E.relocationRecords elf
  boundaries <- forM [(Open, "file_service_fs_open", 0x701634),
                      (Read, "file_service_fs_read", 0x6feeec),
                      (Close, "file_service_fs_close", 0x6ffff4)] $ \(operation, name, expected) -> do
    case [r | r <- relocations, E.symbolName (E.relocationSymbol r) == name, E.relocationType r == 28] of
      [r] -> do
        let pc = E.relocationSite r
            word = E.relocationContent r
            delta = (fromIntegral (word `shiftL` 8) :: Int32) `shiftR` 6
        unless (word .&. 0xff000000 == 0xeb000000
          && executableStart pc && executableStart (pc+4) && pc + 8 + fromIntegral delta == expected)
          (Left ("linked stock file operation is not a direct call: " ++ name))
        pure (Boundary operation pc)
      _ -> Left ("missing or duplicate cold file operation call: " ++ name)
  let previousEnds = start : map (fromInteger . end) body
      flat = B.concat [B.replicate (fromIntegral (low s-before)) 0 <> bytes s | (before,s) <- zip previousEnds body]
  pure (ColdFileService (Span start flat) (map sectionSpan areaCode) (map sectionSpan retired) entries boundaries receipt probe)
