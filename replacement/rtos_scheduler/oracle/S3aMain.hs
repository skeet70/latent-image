{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (forM, forM_, unless, when)
import Data.Aeson (object, (.=))
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import Emulation.NativeObservation (nativeStatus, runnerStatusLabel)
import Emulation.Sha256 (sha256,sha256Hex)
import FujiAF.JSON (encodeCanonical)
import Replacement.RtosOwnFirst.Artifact (loaderSha256)
import Replacement.RtosOwnFirst.Regions (Domain (..),domains,domainLabel)
import Replacement.RtosScheduler.Layout (parseLayout)
import Replacement.RtosScheduler.Oracle (mkEnv,runCases)
import Replacement.RtosScheduler.Regions (parseSchedulerRegions)
import qualified Replacement.RtosPlatform.Aggregate as Agg
import Replacement.RtosScheduler.S3a
import Emulation.SchedulerLockValue (schedulerLocks,underStockValue)
import Replacement.RtosScheduler.Staged (readBanks,stagedAcquires,stagedCode)
import System.Directory (canonicalizePath,createDirectoryIfMissing,doesPathExist,makeAbsolute,removeDirectoryRecursive,setCurrentDirectory)
import System.Environment (getArgs,lookupEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>),takeDirectory)

orFail :: Either String a -> IO a
orFail=either fail pure

optional :: [String] -> String -> IO (Maybe FilePath)
optional args flag = case dropWhile (/= flag) args of
  [] -> pure Nothing
  [_] -> fail (flag ++ " needs a value")
  _ : value : _ -> Just <$> canonicalizePath value

flagValues :: String -> [String] -> [String]
flagValues flag args = [value | (name, value) <- zip args (drop 1 args), name == flag]

main :: IO ()
main=do
  args<-getArgs
  let input name=required args name >>= canonicalizePath
  runner<-input "--runner"
  regionsPath<-input "--regions"
  layoutPath<-input "--layout"
  -- K7a: `--staged-ffboot` runs one domain, with the staged FFBOOT's whole loader as the owned role: A, or B with
  -- `--staged-domain b`.
  side<-orFail (Agg.stagedSide args)
  stagedPath<-optional args "--staged-ffboot"
  ownedPaths<-maybe (mapM input ["--owned-a","--owned-b"]) (const (pure [])) stagedPath
  symbolsPaths<-mapM (optional args) ["--symbols-a","--symbols-b"]
  placementPaths<-mapM (optional args) ["--placements-a","--placements-b"]
  lookupEnv "BUILD_WORKSPACE_DIRECTORY" >>= mapM_ setCurrentDirectory
  loaders<-mapM (\name->input name >>= B.readFile) ["--loader-a","--loader-b"]
  owned<-maybe (mapM B.readFile ownedPaths) (fmap (pure . stagedCode side) . B.readFile) stagedPath
  -- K9: `--staged-bank-symbols` (repeated) maps each bank body its link symbols bound.
  banks<-maybe (pure []) (\path -> readBanks path (flagValues "--staged-bank-symbols" args)) stagedPath
  parsedSymbols<-mapM (traverse (\path->either fail pure . Agg.parseAggregateSymbols =<< B.readFile path)) symbolsPaths
  placements<-mapM (traverse (\path->either fail pure . Agg.parsePlacements =<< B.readFile path)) placementPaths
  work<-required args "--work" >>= makeAbsolute
  summary<-required args "--summary" >>= makeAbsolute
  exists<-doesPathExist work
  when exists (fail "work directory already exists")
  regions<-B.readFile regionsPath >>= orFail . parseSchedulerRegions
  layout<-B.readFile layoutPath >>= orFail . parseLayout
  env<-orFail (mkEnv layout regions)
  let selected = case stagedPath of
        Just _ -> [if side == Agg.stagedSideB then DomainB else DomainA]
        Nothing -> domains
      loaderOf domain = loaders !! (if domain == DomainA then 0 else 1)
  createDirectoryIfMissing True work
  reports<-fmap concat . forM (zip selected (zip3 (map loaderOf selected) owned (zip parsedSymbols placements))) $ \(domain,(loader,bin,(symbolRows,placementRows)))->do
    unless (sha256Hex (sha256 loader)==loaderSha256 domain) (fail "loader identity differs")
    forM services $ \service->do
      let rows=zip [0::Int ..] rowsOf
          rowsOf=scenarios service ++ concat [handlerRotationRows service | stagedPath/=Nothing, side==Agg.stagedSideB || "--stock-handler-rotation" `elem` args]
          label role index=role++"-"++show index
          linked = case (stagedPath, symbolRows, placementRows) of
            (Just _, _, _) -> Just (Staged side bin banks)
            (_, Just parsed, Just plans) -> Just (Aggregate bin parsed plans)
            (_, Just parsed, Nothing) -> Just (Aggregate bin parsed [])
            _ -> Just (Standalone bin)
          spec role index row=makeSpec env domain loader (if role `elem` ["owned","mutant"] then linked else Nothing) service row (label role index)
          build role index row=let raw=spec role index row in case role of "equivalent"->controlSpec True raw; "mutant"->controlSpec False raw; _->raw
          roles=["stock","owned","stock-repeat","equivalent","mutant"]
          cases=[(label role index,build role index row) | (index,row)<-rows,role<-roles]
          directory=work </> domainLabel domain++"-"++serviceName service
      results<-runCases runner directory cases
      let reference index=results M.! label "stock" index
          -- K9's acquire stores its return address in the lock words, stock's 1.
          acquires=stagedAcquires side bin banks
          observation role index=(if stagedPath/=Nothing && role `elem` ["owned","mutant","equivalent"] then underStockValue acquires schedulerLocks (spec "owned" index (rowsOf !! index)) else id) (results M.! label role index)
          diffs role index row=difference (spec "stock" index row) (reference index) (observation role index)
          badStock=[(index,show row,runnerStatusLabel (nativeStatus (reference index))) | (index,row)<-rows,not (contractHolds env domain service row (spec "stock" index row) (reference index))]
          mismatch role=[(index,show row,show (diffs role index row)) | (index,row)<-rows,not (null (diffs role index row))]
          badOwned=[index | (index,row)<-rows,not (contractHolds env domain service row (spec "owned" index row) (observation "owned" index))]
          holds=null badStock && null badOwned && all (null . mismatch) ["owned","stock-repeat","equivalent"] && not (null (mismatch "mutant"))
          report=object ["domain" .= domainLabel domain,"service" .= serviceName service,"cases" .= length rows,"owned_matches" .= (length rows-length (mismatch "owned")),"stock_contract_failures" .= take 5 badStock,"owned_contract_failures" .= take 5 badOwned,"first_mismatches" .= take 5 (mismatch "owned"),"stock_repeat_matches" .= null (mismatch "stock-repeat"),"equivalent_matches" .= null (mismatch "equivalent"),"mutant_refused" .= not (null (mismatch "mutant")),"holds" .= holds]
      putStrLn (domainLabel domain++" "++serviceName service++": "++show (length rows)++" cases; holds="++show holds++"; stock="++show (take 1 badStock)++"; owned="++show (take 1 (mismatch "owned")))
      when holds (removeDirectoryRecursive directory)
      pure (holds,report)
  createDirectoryIfMissing True (takeDirectory summary)
  B.writeFile summary (encodeCanonical (object ["schema" .= (1::Int),"reports" .= map snd reports,"holds" .= all fst reports,"comparison" .= ("Persistent bytes and write multiset, r0, preserved registers/SP at return, CPSR mode/I/F/A; dispatcher stops exclude live frames. Stock callees retained. Equivalent is an independently emitted tail-branch wrapper. Mutant returns 1 without effects."::String),"loader_sha256" .= map (sha256Hex . sha256) loaders,"owned_sha256" .= map (sha256Hex . sha256) owned]))
  forM_ reports $ \(holds,_)->unless holds exitFailure

required :: [String] -> String -> IO String
required arguments flag = case [value | (key, value) <- zip arguments (drop 1 arguments), key == flag] of
  [] -> fail (flag ++ " is required")
  values -> pure (last values)
