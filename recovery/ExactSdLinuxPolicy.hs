module ExactSdLinuxPolicy (LinuxFacts(..), checkIdleDisk) where

import Control.Monad (forM, forM_)
import Data.List (nub, sort, stripPrefix)
import Data.Word (Word32)
import ExactSdMedium (DeviceNumber(..), PartitionIdentity(..))
import qualified FujiAF.Host as H
import System.FilePath ((</>), takeFileName)
import Text.Read (readMaybe)

data LinuxFacts = LinuxFacts
  { listFactDirectory :: FilePath -> IO [FilePath]
  , readFact :: FilePath -> IO String
  , lookupSwapBlock :: FilePath -> IO (Maybe DeviceNumber)
  }

digits :: String -> Bool
digits text = not (null text) && all (`elem` ("0123456789" :: String)) text

number :: String -> IO Word32
number text = case readMaybe text of
  Just value | digits text && show value == text -> pure value
  _ -> H.failH "malformed Linux device number"

blockNumber :: String -> IO DeviceNumber
blockNumber text = case break (== ':') text of
  (major, ':':minor) -> DeviceNumber <$> number major <*> number minor
  _ -> H.failH "malformed Linux major:minor identity"

oneWord :: String -> String -> IO String
oneWord label input = case words input of
  [word] -> pure word
  _ -> H.failH ("cannot identify Linux " ++ label)

partitionInventory :: LinuxFacts -> FilePath -> IO [(FilePath, PartitionIdentity)]
partitionInventory fs sys = do
  children <- listFactDirectory fs sys
  let name = takeFileName sys
      potential = [(child, suffix) | child <- children, Just suffix@(first:_) <- [stripPrefix name child], first `elem` ("0123456789" :: String)]
  H.ensure (length potential <= 64) "Linux partition inventory exceeds the exact-medium profile's bound"
  known <- forM (sort potential) $ \(child, suffix) -> do
    let path = sys </> child
    index <- number suffix
    fact <- readFact fs (path </> "partition") >>= oneWord "partition index" >>= number
    H.ensure (index > 0 && index == fact) "Linux partition node and index disagree"
    dev <- readFact fs (path </> "dev") >>= oneWord "partition device" >>= blockNumber
    pure (path, PartitionIdentity index dev)
  pure known

checkIdleDisk :: LinuxFacts -> FilePath -> DeviceNumber -> IO [PartitionIdentity]
checkIdleDisk fs sys disk = do
  currentDisk <- readFact fs (sys </> "dev") >>= oneWord "whole disk device" >>= blockNumber
  H.ensure (currentDisk == disk) "Linux whole disk node identity differs from the opened device"
  before <- partitionInventory fs sys
  let diskIds = disk : [dev | (_,PartitionIdentity _ dev) <- before]
  H.ensure (length diskIds == length (nub diskIds)) "Linux partition inventory repeats a device identity"
  forM_ (sys : map fst before) $ \entry -> do
    holders <- listFactDirectory fs (entry </> "holders")
    H.ensure (null holders) "SD disk or partition has a kernel holder"
  mounts <- lines <$> readFact fs "/proc/self/mountinfo"
  H.ensure (not (null mounts)) "cannot establish Linux mount state"
  forM_ mounts $ \line -> case words line of
    _:_:mounted:_ -> do
      dev <- blockNumber mounted
      H.ensure (dev `notElem` diskIds) "SD disk or partition is mounted"
    _ -> H.failH "cannot parse Linux mount information"
  swaps <- lines <$> readFact fs "/proc/swaps"
  case swaps of
    header:entries | take 1 (words header) == ["Filename"] -> forM_ entries $ \line -> case words line of
      [source,_,_,_,_] -> do
        dev <- lookupSwapBlock fs source
        H.ensure (maybe True (`notElem` diskIds) dev) "SD disk or partition is active swap"
      _ -> H.failH "cannot parse Linux swap information"
    _ -> H.failH "cannot establish Linux swap state"
  after <- partitionInventory fs sys
  H.ensure (after == before) "Linux partition inventory changed during admission"
  pure (map snd before)
