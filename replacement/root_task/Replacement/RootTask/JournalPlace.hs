-- | The file service's startup journal in the card area too: another link of the service in the same extent, its entries,
-- and the code of the copy in its own.
module Replacement.RootTask.JournalPlace (copyJournal, updateService, losesStops, serviceWords, holdsService) where

import Control.Monad (forM, unless)
import Data.Bits (shiftL, shiftR, (.&.))
import qualified Data.ByteString as B
import Data.Int (Int32)
import Data.List (sort)
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.FileService.Cold (ColdFileService (..), Entry (..), JournalPlace (..), Span (..), journalPlace)
import Replacement.RootTask.InPlace (applyChanges, serviceStops, spins)
import Replacement.RootTask.NandGuards (Change (..))

wordAt :: B.ByteString -> Word32 -> Word32
wordAt bytes at = sum [fromIntegral (B.index bytes (fromIntegral at + i)) `shiftL` (8 * i) | i <- [0 .. 3]]

spanWords :: Span -> [(Word32, Word32)]
spanWords (Span start bytes) = [(start + at, wordAt bytes at) | at <- [0, 4 .. fromIntegral (B.length bytes) - 4]]

-- | The bank words of a link: its body, then the code of the journal's copy.
serviceWords :: ColdFileService -> M.Map Word32 Word32
serviceWords service = M.fromList (concatMap spanWords (coldBody service : coldAreaCode service))

-- | Whether the bank holds the link, the words a stage binds to a card's layout aside.
holdsService :: B.ByteString -> ColdFileService -> Bool
holdsService parent service = and [wordAt parent at == word | (at, word) <- M.toList (serviceWords service), at `notElem` bound]
  where bound = layoutWords service

-- | The words a stage binds to a card's layout.
layoutWords :: ColdFileService -> [Word32]
layoutWords service = case journalPlace service of
  Just (InFile layout) -> [layout + 4, layout + 8, layout + 12]
  Just (InFileAndArea layout) -> [layout + 4, layout + 8, layout + 12]
  Nothing -> []

-- | The changes from @old@ to @new@ on @parent@. @thunk@ is where the parent keeps the second spin's panic, and
-- @viaCheck@ says whether an entry goes through the start-up check, which branches on to the media task itself.
copyJournal :: Word32 -> (Word32 -> Bool) -> ColdFileService -> ColdFileService -> B.ByteString -> Either String [Change]
copyJournal thunk viaCheck old new parent = do
  case (journalPlace old, journalPlace new) of
    (Just (InFile _), Just (InFileAndArea _)) -> Right ()
    _ -> Left "the stage takes a journal in the file alone and adds the card area"
  replaceService thunk viaCheck old new parent

-- | 'copyJournal' between two links that both keep the journal's copy in the card area. The parent holds the second
-- spin's panic at @thunk@ already.
updateService :: Word32 -> (Word32 -> Bool) -> ColdFileService -> ColdFileService -> B.ByteString -> Either String [Change]
updateService thunk viaCheck old new parent = do
  case (journalPlace old, journalPlace new) of
    (Just (InFileAndArea _), Just (InFileAndArea _)) -> Right ()
    _ -> Left "the two file service links do not both copy the journal to the card area"
  let Span start body = coldBody new
  case spins start body of
    [first, second] | sort (map (wordAt body . subtract start) [first, second]) == [0xeafffffd, 0xeafffffe] -> Right ()
    found -> Left ("the new link has " ++ show (length found) ++ " spins, not the panic handler and the full handle table")
  unless (null [at | Span base code <- coldAreaCode new, at <- spins base code]) (Left "the journal's copy spins")
  changes <- replaceService thunk viaCheck old new parent
  unless (null [c | c <- changes, changeAddress c `elem` [thunk, thunk + 4, thunk + 8]]) (Left "the parent does not hold the panic of the full handle table")
  Right changes

-- | Whether the raw link @new@ would put spins back where the bound link @old@ has panics.
losesStops :: ColdFileService -> ColdFileService -> Bool
losesStops old new = count new > count old
  where count service = let Span start body = coldBody service in length (spins start body)

replaceService :: Word32 -> (Word32 -> Bool) -> ColdFileService -> ColdFileService -> B.ByteString -> Either String [Change]
replaceService thunk viaCheck old new parent = do
  unless (holdsService parent old) (Left "the parent bank does not hold the old file service link")
  unless (spanAddress (coldBody old) == spanAddress (coldBody new)) (Left "the two links start apart")
  unless (map entrySite (coldEntries old) == map entrySite (coldEntries new)) (Left "the two links have different entries")
  unless (outside old == outside new) (Left "the two links differ outside their bodies and entries")
  entries <- forM (zip (coldEntries old) (coldEntries new)) $ \(was, is) -> do
    let site = entrySite was
        held = wordAt parent site
    if held == branchTo site (entryTarget was) then Right (site, branchTo site (entryTarget is))
      else if viaCheck site && entryTarget was == entryTarget is then Right (site, held)
      else Left ("the parent does not enter the old link at 0x" ++ showHex site "")
  let layout = M.fromList (zip (layoutWords new) (map (wordAt parent) (layoutWords old)))
      target = layout <> serviceWords new
      vacated = M.map (const 0) (serviceWords old)
      claimed = M.keys (target `M.difference` vacated)
  case [at | at <- claimed, wordAt parent at /= 0] of
    [] -> Right ()
    at : _ -> Left ("the new link needs 0x" ++ showHex at "" ++ ", which is not free")
  let placed = applyChanges parent (changed (M.union target vacated <> M.fromList entries))
      Span start body = coldBody new
  stops <- concat <$> mapM (serviceStops thunk placed) (spins start body)
  let final = M.fromList [(changeAddress c, changeNew c) | c <- stops] <> target <> vacated <> M.fromList entries
  Right (changed final)
  where
    outside service = [word | extent <- coldRetired service, word@(at, _) <- spanWords extent, at `notElem` map entrySite (coldEntries service)]
    changed wanted = [Change at (wordAt parent at) word | (at, word) <- M.toAscList wanted, wordAt parent at /= word]

branchTo :: Word32 -> Word32 -> Word32
branchTo site to = 0xea000000 + (fromIntegral ((fromIntegral (to - site - 8) :: Int32) `shiftR` 2) .&. 0xffffff)
